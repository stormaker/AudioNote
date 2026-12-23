use super::{Codec, ExportProfile, Result};
use mp3lame_encoder::{
    Bitrate, Builder, FlushGap, InterleavedPcm, MonoPcm, VbrMode, max_required_buffer_size,
};
use objc2_audio_toolbox::*;
use objc2_core_audio_types::*;
use objc2_core_foundation::CFURL;
use std::{
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
    process::Command,
    ptr::{NonNull, null_mut},
};

const BLOCK_FRAMES: usize = 4096;

pub(super) fn resample(input: &Path, output: &Path, profile: ExportProfile) -> Result<()> {
    let format = format!("LEI{}@{}", profile.codec.input_bits(), profile.rate);
    let channels = profile.channels.to_string();
    afconvert(
        &["-f", "WAVE", "-d", &format, "-c", &channels, "-r", "127"],
        input,
        output,
    )
}

pub(super) fn aac(input: &Path, output: &Path, profile: ExportProfile, kbps: u16) -> Result<()> {
    let format = format!("aac@{}", profile.rate);
    let bitrate = (u32::from(kbps) * 1000).to_string();
    let channels = profile.channels.to_string();
    afconvert(
        &[
            "-f", "m4af", "-d", &format, "-c", &channels, "-b", &bitrate, "-s", "1", "--mix", "-r",
            "127",
        ],
        input,
        output,
    )
}

pub(super) fn convert_pcm(
    input: &Path,
    output: &Path,
    profile: ExportProfile,
    container: &str,
    float: bool,
) -> Result<()> {
    let format = if float {
        format!("LEF32@{}", profile.rate)
    } else {
        format!("LEI{}@{}", profile.codec.input_bits(), profile.rate)
    };
    let channels = profile.channels.to_string();
    afconvert(
        &[
            "-f", container, "-d", &format, "-c", &channels, "--mix", "-r", "127",
        ],
        input,
        output,
    )
}

pub(super) fn flac_spool(input: &Path, output: &Path) -> Result<()> {
    afconvert(&["-f", "flac", "-d", "flac"], input, output)
}

fn afconvert(options: &[&str], input: &Path, output: &Path) -> Result<()> {
    let result = Command::new("/usr/bin/afconvert")
        .args(options)
        .arg(input)
        .arg(output)
        .output()?;
    if !result.status.success() {
        return Err(format!(
            "Apple audio converter failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        )
        .into());
    }
    Ok(())
}

pub(super) fn mp3(
    input: &Path,
    output: &mut File,
    profile: ExportProfile,
    kbps: u16,
) -> Result<()> {
    let mut reader = hound::WavReader::open(input)?;
    let mut samples = reader.samples::<i32>();
    mp3_blocks(output, profile, kbps, true, |pcm| {
        let mut count = 0;
        // Advance the buffer first: zip drops an item from its first iterator when the second ends.
        for (slot, sample) in pcm.iter_mut().zip(samples.by_ref()) {
            *slot = sample? as f32 / 8_388_608.0;
            count += 1;
        }
        Ok(count)
    })
}

pub(super) fn mp3_spool(
    input: &Path,
    output: &mut File,
    profile: ExportProfile,
    kbps: u16,
) -> Result<()> {
    let (_, frames, _) = audio_info(input, kAudioFileCAFType)?;
    // LAME's seek header stores the stream byte length in an unsigned 32-bit field.
    // CBR playback works without it. Leave room for encoder padding and tag overhead.
    let encoded_bytes = u128::from(frames) * u128::from(kbps) * 125 / u128::from(profile.rate);
    let write_seek_tag = encoded_bytes + 16_384 <= u128::from(u32::MAX);
    let url = CFURL::from_file_path(input).ok_or("Invalid MP3 source path")?;
    let mut file = null_mut();
    let status = unsafe { ExtAudioFileOpenURL(&url, NonNull::from(&mut file)) };
    if status != 0 || file.is_null() {
        return Err(format!("Cannot open MP3 source: Core Audio OSStatus {status}").into());
    }
    let source = PcmReader(file);
    let channels = u32::from(profile.channels);
    let bytes_per_frame = channels * size_of::<f32>() as u32;
    let mut format = AudioStreamBasicDescription {
        mSampleRate: f64::from(profile.rate),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: bytes_per_frame,
        mFramesPerPacket: 1,
        mBytesPerFrame: bytes_per_frame,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    };
    let status = unsafe {
        ExtAudioFileSetProperty(
            source.0,
            kExtAudioFileProperty_ClientDataFormat,
            size_of::<AudioStreamBasicDescription>() as u32,
            NonNull::from(&mut format).cast(),
        )
    };
    if status != 0 {
        return Err(format!("Cannot configure MP3 source: Core Audio OSStatus {status}").into());
    }

    mp3_blocks(output, profile, kbps, write_seek_tag, |pcm| {
        let mut frames = (pcm.len() / channels as usize) as u32;
        let mut buffers = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: channels,
                mDataByteSize: frames * bytes_per_frame,
                mData: pcm.as_mut_ptr().cast(),
            }],
        };
        let status = unsafe {
            ExtAudioFileRead(
                source.0,
                NonNull::from(&mut frames),
                NonNull::from(&mut buffers),
            )
        };
        if status != 0 {
            return Err(format!("Cannot read MP3 source: Core Audio OSStatus {status}").into());
        }
        Ok(frames as usize * channels as usize)
    })
}

struct PcmReader(ExtAudioFileRef);

impl Drop for PcmReader {
    fn drop(&mut self) {
        unsafe { ExtAudioFileDispose(self.0) };
    }
}

fn mp3_blocks(
    output: &mut File,
    profile: ExportProfile,
    kbps: u16,
    write_seek_tag: bool,
    mut read: impl FnMut(&mut [f32]) -> Result<usize>,
) -> Result<()> {
    let bitrate = match kbps {
        96 => Bitrate::Kbps96,
        128 => Bitrate::Kbps128,
        192 => Bitrate::Kbps192,
        320 => Bitrate::Kbps320,
        _ => return Err("Unsupported MP3 bitrate".into()),
    };
    let mut encoder = Builder::new()
        .ok_or("Unable to allocate the MP3 encoder")?
        .with_num_channels(profile.channels as u8)?
        .with_sample_rate(profile.rate)?
        .with_brate(bitrate)?
        .with_vbr_mode(VbrMode::Off)?
        .with_to_write_vbr_tag(write_seek_tag)?
        .build()?;
    let channels = usize::from(profile.channels);
    let mut pcm = vec![0.0_f32; BLOCK_FRAMES * channels];
    let mut payload = Vec::with_capacity(max_required_buffer_size(BLOCK_FRAMES));
    let mut writer = BufWriter::new(output);
    loop {
        let count = read(&mut pcm)?;
        if count == 0 {
            break;
        }
        if count > pcm.len() || !count.is_multiple_of(channels) {
            return Err("MP3 source returned an invalid sample count".into());
        }
        payload.clear();
        if channels == 1 {
            encoder.encode_to_vec(MonoPcm(&pcm[..count]), &mut payload)?;
        } else {
            encoder.encode_to_vec(InterleavedPcm(&pcm[..count]), &mut payload)?;
        }
        writer.write_all(&payload)?;
    }
    payload.clear();
    encoder.flush_to_vec::<FlushGap>(&mut payload)?;
    writer.write_all(&payload)?;
    if write_seek_tag {
        payload.clear();
        payload.reserve(encoder.lame_tag_size());
        if encoder.lame_tag_encode_to_vec(&mut payload).is_some() {
            writer.seek(SeekFrom::Start(encoder.id3v2_tag_size() as u64))?;
            writer.write_all(&payload)?;
        }
    }
    writer.flush()?;
    Ok(())
}

pub(super) fn flac(
    input: &Path,
    output: &mut File,
    profile: ExportProfile,
    bits: u16,
) -> Result<()> {
    use libflac_rs::{Encoder, EncoderConfig};
    let mut reader = hound::WavReader::open(input)?;
    let samples = reader
        .samples::<i32>()
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let config = EncoderConfig::new(profile.channels.into(), bits.into(), profile.rate)
        .with_compression_level(5);
    output.write_all(&Encoder::new(config).encode(&samples))?;
    Ok(())
}

pub(super) fn verify(path: &Path, profile: ExportProfile) -> Result<()> {
    let (container, codec) = match profile.codec {
        Codec::M4a(_) => (kAudioFileM4AType, kAudioFormatMPEG4AAC),
        Codec::Mp3(_) => (kAudioFileMP3Type, kAudioFormatMPEGLayer3),
        Codec::Flac(_) => (kAudioFileFLACType, kAudioFormatFLAC),
        Codec::Wav(_) => (kAudioFileRF64Type, kAudioFormatLinearPCM),
    };
    let (file_format, packet_count, stream_format) = audio_info(path, container)?;
    let valid_container = file_format == container
        || (matches!(profile.codec, Codec::Wav(_)) && file_format == kAudioFileWAVEType);
    let valid_depth = match profile.codec {
        Codec::Wav(bits) => {
            stream_format.mBitsPerChannel == u32::from(bits)
                && stream_format.mFormatFlags & kAudioFormatFlagIsSignedInteger != 0
        }
        Codec::Flac(16) => stream_format.mFormatFlags == kAppleLosslessFormatFlag_16BitSourceData,
        Codec::Flac(24) => stream_format.mFormatFlags == kAppleLosslessFormatFlag_24BitSourceData,
        _ => true,
    };
    if !valid_container
        || !valid_depth
        || packet_count == 0
        || stream_format.mFormatID != codec
        || stream_format.mSampleRate != f64::from(profile.rate)
        || stream_format.mChannelsPerFrame != u32::from(profile.channels)
    {
        return Err(format!("Encoder output could not be verified: container {file_format:08x}, {packet_count} packets, {stream_format:?}").into());
    }
    Ok(())
}

pub(super) fn verify_spool(path: &Path) -> Result<()> {
    let (file_format, packet_count, format) = audio_info(path, kAudioFileCAFType)?;
    if file_format != kAudioFileCAFType
        || packet_count == 0
        || format.mFormatID != kAudioFormatLinearPCM
        || format.mFormatFlags & kAudioFormatFlagIsFloat == 0
        || format.mFormatFlags & (kAudioFormatFlagIsBigEndian | kAudioFormatFlagIsNonInterleaved)
            != 0
        || format.mBitsPerChannel != 32
        || !(1..=2).contains(&format.mChannelsPerFrame)
        || format.mBytesPerFrame != format.mChannelsPerFrame * size_of::<f32>() as u32
        || !(8_000.0..=384_000.0).contains(&format.mSampleRate)
    {
        return Err(format!("Invalid recording source: container {file_format:08x}, {packet_count} packets, {format:?}").into());
    }
    Ok(())
}

fn audio_info(
    path: &Path,
    type_hint: AudioFileTypeID,
) -> Result<(AudioFileTypeID, u64, AudioStreamBasicDescription)> {
    let url = CFURL::from_file_path(path).ok_or("Invalid audio file path")?;
    let mut id = null_mut();
    let status = unsafe {
        AudioFileOpenURL(
            &url,
            AudioFilePermissions::ReadPermission,
            type_hint,
            NonNull::from(&mut id),
        )
    };
    if status != 0 || id.is_null() {
        return Err(format!("Cannot open audio file: Core Audio OSStatus {status}").into());
    }
    let mut file_format = 0_u32;
    let mut packet_count = 0_u64;
    let mut stream_format = AudioStreamBasicDescription {
        mSampleRate: 0.0,
        mFormatID: 0,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 0,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 0,
        mBitsPerChannel: 0,
        mReserved: 0,
    };
    let property = |selector, size, destination| {
        let mut size = size as u32;
        let status =
            unsafe { AudioFileGetProperty(id, selector, NonNull::from(&mut size), destination) };
        (status, size)
    };
    let container_status = property(
        kAudioFilePropertyFileFormat,
        size_of::<u32>(),
        NonNull::from(&mut file_format).cast(),
    );
    let packet_status = property(
        kAudioFilePropertyAudioDataPacketCount,
        size_of::<u64>(),
        NonNull::from(&mut packet_count).cast(),
    );
    let format_status = property(
        kAudioFilePropertyDataFormat,
        size_of::<AudioStreamBasicDescription>(),
        NonNull::from(&mut stream_format).cast(),
    );
    let close_status = unsafe { AudioFileClose(id) };
    if container_status != (0, size_of::<u32>() as u32)
        || packet_status != (0, size_of::<u64>() as u32)
        || format_status != (0, size_of::<AudioStreamBasicDescription>() as u32)
        || close_status != 0
    {
        return Err(format!("Cannot inspect audio file: Core Audio statuses {container_status:?}, {packet_status:?}, {format_status:?}, {close_status}").into());
    }
    Ok((file_format, packet_count, stream_format))
}
