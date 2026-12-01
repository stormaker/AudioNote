use super::{Capture, InputQueue, Result, queue};
use objc2::AnyThread;
use objc2_core_audio::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString, NSUUID};
use std::{
    ffi::c_void,
    mem::{MaybeUninit, size_of},
    ptr::{NonNull, null},
    slice,
    sync::{Arc, atomic::Ordering::Relaxed},
};

pub struct Process {
    pub object: AudioObjectID,
    pub pid: i32,
    pub bundle_id: String,
}

pub enum Scope {
    System { exclude: Option<AudioObjectID> },
    Process(AudioObjectID),
}

fn check(stage: &str, status: i32) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(format!("{stage}: Core Audio OSStatus {status}").into())
    }
}

fn address(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

// The caller selects a HAL property documented to return exactly T.
unsafe fn property<T: Copy>(object: AudioObjectID, selector: u32) -> Result<T> {
    let mut value = MaybeUninit::<T>::uninit();
    let mut size = size_of::<T>() as u32;
    check("Read property", unsafe {
        AudioObjectGetPropertyData(
            object,
            NonNull::from(&mut address(selector)),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut value).cast(),
        )
    })?;
    if size as usize != size_of::<T>() {
        return Err("Unexpected Core Audio property size".into());
    }
    Ok(unsafe { value.assume_init() })
}

fn string_property(object: AudioObjectID, selector: u32) -> Result<String> {
    // Core Audio transfers ownership of these string properties to the caller.
    let raw = unsafe { property::<*mut CFString>(object, selector) }?;
    let pointer = NonNull::new(raw).ok_or("Core Audio returned an empty string property")?;
    Ok(unsafe { CFRetained::from_raw(pointer) }.to_string())
}

pub fn processes() -> Result<Vec<Process>> {
    let system = kAudioObjectSystemObject as AudioObjectID;
    let mut selector = address(kAudioHardwarePropertyProcessObjectList);
    let mut size = 0_u32;
    check("Size process list", unsafe {
        AudioObjectGetPropertyDataSize(
            system,
            NonNull::from(&mut selector),
            0,
            null(),
            NonNull::from(&mut size),
        )
    })?;
    if size == 0 {
        return Ok(Vec::new());
    }
    if !(size as usize).is_multiple_of(size_of::<AudioObjectID>()) {
        return Err("Malformed Core Audio process list size".into());
    }
    let mut objects = vec![0_u32; size as usize / size_of::<AudioObjectID>()];
    check("Read process list", unsafe {
        AudioObjectGetPropertyData(
            system,
            NonNull::from(&mut selector),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(objects.as_mut_ptr()).unwrap().cast(),
        )
    })?;
    objects.truncate(size as usize / size_of::<AudioObjectID>());
    Ok(objects
        .into_iter()
        .filter_map(|object| {
            let pid = unsafe { property(object, kAudioProcessPropertyPID) }.ok()?;
            let bundle_id = string_property(object, kAudioProcessPropertyBundleID)
                .ok()
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| String::from("(no bundle ID)"));
            Some(Process {
                object,
                pid,
                bundle_id,
            })
        })
        .collect())
}

pub fn is_playing(process: &Process) -> bool {
    unsafe { property::<u32>(process.object, kAudioProcessPropertyIsRunningOutput) }
        .is_ok_and(|active| active != 0)
}

#[derive(Default)]
pub struct Tap {
    tap: AudioObjectID,
    device: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    context: Option<NonNull<InputQueue>>,
    started: bool,
}

impl Drop for Tap {
    fn drop(&mut self) {
        // A failed IOProc destruction can leave Core Audio holding the callback pointer.
        let mut may_release_context = self.proc_id.is_none();
        unsafe {
            if self.started {
                let _ = AudioDeviceStop(self.device, self.proc_id);
            }
            if self.proc_id.is_some() {
                may_release_context = AudioDeviceDestroyIOProcID(self.device, self.proc_id) == 0;
            }
            if self.device != 0 {
                let _ = AudioHardwareDestroyAggregateDevice(self.device);
            }
            if self.tap != 0 {
                let _ = AudioHardwareDestroyProcessTap(self.tap);
            }
            if may_release_context && let Some(context) = self.context.take() {
                drop(Box::from_raw(context.as_ptr()));
            }
        }
    }
}

pub(super) fn open(scope: Scope) -> Result<Capture<Tap>> {
    let mut handle = Tap::default();
    let (include, ids) = match scope {
        Scope::Process(object) => (true, Some(object)),
        Scope::System { exclude } => (false, exclude),
    };
    let ids: Vec<_> = ids.into_iter().map(NSNumber::new_u32).collect();
    let processes = NSArray::from_retained_slice(&ids);
    let desc = unsafe {
        if include {
            CATapDescription::initStereoMixdownOfProcesses(CATapDescription::alloc(), &processes)
        } else {
            CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &processes,
            )
        }
    };
    unsafe {
        desc.setName(&NSString::from_str("AudioNote Capture"));
        desc.setPrivate(true);
        desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
        check(
            "Create process tap",
            AudioHardwareCreateProcessTap(Some(&desc), &mut handle.tap),
        )?;
    }

    let format: AudioStreamBasicDescription =
        unsafe { property(handle.tap, kAudioTapPropertyFormat) }?;
    if format.mFormatID != kAudioFormatLinearPCM
        || format.mFormatFlags
            & (kAudioFormatFlagIsFloat
                | kAudioFormatFlagIsBigEndian
                | kAudioFormatFlagIsNonInterleaved)
            != kAudioFormatFlagIsFloat
        || format.mBitsPerChannel != 32
        || format.mBytesPerFrame != 4 * format.mChannelsPerFrame
        || format.mChannelsPerFrame != 2
        || format.mSampleRate.fract() != 0.0
    {
        return Err(format!("Unsupported tap format: {format:?}").into());
    }

    let tap_uid = string_property(handle.tap, kAudioTapPropertyUID)?;
    let aggregate_uid = NSUUID::UUID().UUIDString().to_string();
    let one = CFNumber::new_i32(1);
    let sub = CFDictionary::<CFString, CFType>::from_slices(
        &[&CFString::from_str("uid"), &CFString::from_str("drift")],
        &[&CFString::from_str(&tap_uid), &one],
    );
    let taps = CFArray::from_objects(&[&*sub]);
    let aggregate = CFDictionary::<CFString, CFType>::from_slices(
        &[
            &CFString::from_str("uid"),
            &CFString::from_str("name"),
            &CFString::from_str("private"),
            &CFString::from_str("taps"),
        ],
        &[
            &CFString::from_str(&aggregate_uid),
            &CFString::from_str("AudioNote Private Capture"),
            &one,
            &taps,
        ],
    );
    check("Create aggregate device", unsafe {
        AudioHardwareCreateAggregateDevice(aggregate.as_opaque(), NonNull::from(&mut handle.device))
    })?;

    let rate = format.mSampleRate as u32;
    let channels = format.mChannelsPerFrame as u16;
    let (input, consumer) = queue(rate, channels)?;
    let stats = Arc::clone(&input.stats);
    let context = NonNull::from(Box::leak(Box::new(input)));
    handle.context = Some(context);
    unsafe {
        check(
            "Register tap capture callback",
            AudioDeviceCreateIOProcID(
                handle.device,
                Some(on_audio),
                context.as_ptr().cast(),
                NonNull::from(&mut handle.proc_id),
            ),
        )?;
        check(
            "Start tap capture",
            AudioDeviceStart(handle.device, handle.proc_id),
        )?;
    }
    handle.started = true;
    Ok(Capture {
        stream: handle,
        consumer: consumer.pcm,
        stamps: consumer.stamps,
        stats,
        rate,
        channels,
    })
}

unsafe extern "C-unwind" fn on_audio(
    _: AudioObjectID,
    _: NonNull<AudioTimeStamp>,
    input: NonNull<AudioBufferList>,
    timestamp: NonNull<AudioTimeStamp>,
    _: NonNull<AudioBufferList>,
    _: NonNull<AudioTimeStamp>,
    context: *mut c_void,
) -> i32 {
    // Core Audio provides a single interleaved buffer for the negotiated stereo tap.
    let queue = unsafe { &mut *context.cast::<InputQueue>() };
    let list = unsafe { input.as_ref() };
    if list.mNumberBuffers == 0 {
        return 0;
    }
    let buffer = &list.mBuffers[0];
    if buffer.mDataByteSize == 0 {
        return 0;
    }
    if list.mNumberBuffers != 1
        || buffer.mNumberChannels as usize != queue.channels
        || !(buffer.mDataByteSize as usize).is_multiple_of(size_of::<f32>())
        || buffer.mData.is_null()
        || !buffer.mData.cast::<f32>().is_aligned()
    {
        queue.stats.bad_buffer.store(true, Relaxed);
        return 0;
    }
    let samples = unsafe {
        slice::from_raw_parts(
            buffer.mData.cast::<f32>(),
            buffer.mDataByteSize as usize / size_of::<f32>(),
        )
    };
    let timestamp = unsafe { timestamp.as_ref() };
    let time_ns = if timestamp
        .mFlags
        .contains(AudioTimeStampFlags::HostTimeValid)
    {
        unsafe { AudioConvertHostTimeToNanos(timestamp.mHostTime) }
    } else {
        0
    };
    queue.write(samples, time_ns);
    0
}
