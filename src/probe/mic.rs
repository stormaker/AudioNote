use super::{Capture, Result, queue};
use block2::RcBlock;
use cpal::{
    Device, DeviceId, SampleFormat, Stream,
    traits::{DeviceTrait, HostTrait},
};
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use std::{
    sync::{Arc, atomic::Ordering::Relaxed, mpsc},
    time::Duration,
};

pub(crate) fn devices() -> Result<Vec<(String, String)>> {
    cpal::default_host()
        .input_devices()?
        .map(|device| {
            Ok((
                device.id()?.id().to_owned(),
                device.description()?.name().to_owned(),
            ))
        })
        .collect()
}

pub fn list() -> Result<()> {
    for (id, label) in devices()? {
        println!("{id}\t{label}");
    }
    Ok(())
}

fn choose_device(id: &str) -> Result<Device> {
    let host = cpal::default_host();
    let device = if id == "default" {
        host.default_input_device()
            .ok_or("No default microphone is available")?
    } else {
        let target = DeviceId::new(host.id(), id);
        host.input_devices()?
            .find(|candidate| {
                candidate
                    .id()
                    .is_ok_and(|candidate_id| candidate_id == target)
            })
            .ok_or_else(|| {
                format!("Input device {id} is unavailable. Run list-mics and select its exact ID.")
            })?
    };
    if !device.supports_input() {
        return Err("The selected device does not have audio inputs".into());
    }
    Ok(device)
}

pub(crate) fn permission_state() -> Result<&'static str> {
    let kind =
        unsafe { AVMediaTypeAudio }.ok_or("AVFoundation microphone media type is unavailable")?;
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) };
    let name = match status {
        AVAuthorizationStatus::Authorized => "authorized",
        AVAuthorizationStatus::Denied => "denied",
        AVAuthorizationStatus::Restricted => "restricted",
        AVAuthorizationStatus::NotDetermined => "not-determined",
        _ => "unknown",
    };
    Ok(name)
}

pub fn permission_status() -> Result<()> {
    println!("{}", permission_state()?);
    Ok(())
}

pub fn authorize() -> Result<()> {
    let kind = unsafe { AVMediaTypeAudio }
        .ok_or("AVFoundation could not resolve microphone media type")?;
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) };
    if status == AVAuthorizationStatus::Authorized {
        return Ok(());
    }
    if status != AVAuthorizationStatus::NotDetermined {
        return Err("Microphone access is denied or restricted. Check macOS Privacy & Security → Microphone.".into());
    }
    let (sender, receiver) = mpsc::channel();
    let callback = RcBlock::new(move |authorized: Bool| {
        let _ = sender.send(authorized.as_bool());
    });
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &callback) };
    if receiver.recv_timeout(Duration::from_secs(45))? {
        Ok(())
    } else {
        Err("Microphone access was not granted".into())
    }
}

pub(super) fn prepare(id: &str) -> Result<Capture<Stream>> {
    let device = choose_device(id)?;
    authorize()?;
    prepare_device(device)
}

pub(super) fn prepare_authorized(id: &str) -> Result<Capture<Stream>> {
    if permission_state()? != "authorized" {
        return Err("Microphone preview requires existing system authorization".into());
    }
    prepare_device(choose_device(id)?)
}

fn prepare_device(device: Device) -> Result<Capture<Stream>> {
    let supported = device.default_input_config()?;
    let config = supported.config();
    let (mut input, consumer) = queue(config.sample_rate, config.channels)?;
    let stats = Arc::clone(&input.stats);
    let error_stats = Arc::clone(&stats);
    if !device.supports_input() {
        return Err("The selected input disconnected before capture".into());
    }
    let timeout = Some(Duration::from_secs(2));
    let on_error = move |_error| error_stats.bad_buffer.store(true, Relaxed);
    let stream = match supported.sample_format() {
        SampleFormat::F32 => device.build_input_stream(
            config,
            move |samples: &[f32], info| input.write(samples, capture_time(info)),
            on_error,
            timeout,
        )?,
        SampleFormat::I16 => device.build_input_stream(
            config,
            move |samples: &[i16], info| input.write_i16(samples, capture_time(info)),
            on_error,
            timeout,
        )?,
        other => return Err(format!("Unsupported microphone format: {other}").into()),
    };
    if !device.supports_input() {
        return Err("The selected input disconnected before capture".into());
    }
    Ok(Capture {
        stream,
        consumer: consumer.pcm,
        stamps: consumer.stamps,
        stats,
        rate: config.sample_rate,
        channels: config.channels,
    })
}

fn capture_time(info: &cpal::InputCallbackInfo) -> u64 {
    u64::try_from(info.timestamp().capture.as_nanos()).unwrap_or(0)
}
