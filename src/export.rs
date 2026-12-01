mod encoders;

use std::{
    error::Error,
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
};
use tempfile::NamedTempFile;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const MAX_PROBE_SECONDS: u32 = 60;

#[derive(Clone, Copy)]
enum Codec {
    Wav(u16),
    M4a(u16),
    Mp3(u16),
    Flac(u16),
}

impl Codec {
    fn extension(self) -> &'static str {
        match self {
            Self::Wav(_) => "wav",
            Self::M4a(_) => "m4a",
            Self::Mp3(_) => "mp3",
            Self::Flac(_) => "flac",
        }
    }

    fn input_bits(self) -> u16 {
        match self {
            Self::Wav(bits) | Self::Flac(bits) => bits,
            Self::M4a(_) | Self::Mp3(_) => 24,
        }
    }
}

#[derive(Clone, Copy)]
pub struct ExportProfile {
    codec: Codec,
    rate: u32,
    channels: u16,
}

impl ExportProfile {
    pub fn parse(path: &Path, options: &[String]) -> Result<Self> {
        let mut rate = None;
        let mut channels = None;
        let mut bits = None;
        let mut kbps = None;
        let mut args = options.iter();
        while let Some(flag) = args.next() {
            let target = match flag.as_str() {
                "--rate" => &mut rate,
                "--channels" => &mut channels,
                "--bits" => &mut bits,
                "--kbps" => &mut kbps,
                _ => return Err(format!("Unknown export option: {flag}").into()),
            };
            if target.is_some() {
                return Err(format!("Duplicate export option: {flag}").into());
            }
            *target = Some(
                args.next()
                    .ok_or_else(|| format!("Missing value for {flag}"))?
                    .parse::<u32>()?,
            );
        }
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .ok_or("Specify .wav, .m4a, .mp3 or .flac")?
            .to_ascii_lowercase();
        let rate = rate.unwrap_or(if extension == "mp3" { 44_100 } else { 48_000 });
        let channels = channels.unwrap_or(if extension == "m4a" { 1 } else { 2 });
        if !matches!(rate, 44_100 | 48_000) || !matches!(channels, 1 | 2) {
            return Err("Export requires 44100 or 48000 Hz and 1 or 2 channels".into());
        }
        let codec = match extension.as_str() {
            "wav" | "flac" => {
                let depth = bits.unwrap_or(24);
                if kbps.is_some() || !matches!(depth, 16 | 24) {
                    return Err("WAV and FLAC accept --bits 16 or 24".into());
                }
                if extension == "wav" {
                    Codec::Wav(depth as u16)
                } else {
                    Codec::Flac(depth as u16)
                }
            }
            "m4a" | "mp3" => {
                let (allowed, default) = match (extension.as_str(), channels) {
                    ("m4a", 1) => ([64, 96, 128], 96),
                    ("m4a", _) => ([128, 192, 256], 192),
                    ("mp3", 1) => ([96, 128, 192], 128),
                    _ => ([128, 192, 320], 192),
                };
                let bitrate = kbps.unwrap_or(default);
                if bits.is_some() || !allowed.contains(&bitrate) {
                    return Err(format!(
                        "Use --kbps {} / {} / {} for {extension} with {channels} channel(s)",
                        allowed[0], allowed[1], allowed[2]
                    )
                    .into());
                }
                if extension == "m4a" {
                    Codec::M4a(bitrate as u16)
                } else {
                    Codec::Mp3(bitrate as u16)
                }
            }
            _ => return Err("Specify .wav, .m4a, .mp3 or .flac".into()),
        };
        Ok(Self {
            codec,
            rate,
            channels: channels as u16,
        })
    }
}

pub fn export_file(input: &Path, output: &Path, profile: ExportProfile) -> Result<()> {
    let mut result = export_target(output, profile)?;
    let parent = result.path().parent().ok_or("Missing export folder")?;
    if matches!(profile.codec, Codec::Wav(_)) {
        prepare_pcm(input, &result, profile)?;
    } else {
        let pcm = NamedTempFile::new_in(parent)?;
        prepare_pcm(input, &pcm, profile)?;
        verify_pcm(pcm.path(), profile)?;
        match profile.codec {
            Codec::M4a(kbps) => encoders::aac(pcm.path(), result.path(), profile, kbps)?,
            Codec::Mp3(kbps) => encoders::mp3(pcm.path(), result.as_file_mut(), profile, kbps)?,
            Codec::Flac(bits) => encoders::flac(pcm.path(), result.as_file_mut(), profile, bits)?,
            Codec::Wav(_) => unreachable!("WAV was handled above"),
        }
    }
    if matches!(profile.codec, Codec::Wav(_)) {
        verify_pcm(result.path(), profile)?;
    } else {
        encoders::verify(result.path(), profile)?;
    }
    publish_export(result, output)
}

/// Export a finalized interleaved Float32 CAF spool with fixed-size audio buffers.
/// The input is left in place, including on failure.
pub fn export_spool(input: &Path, output: &Path, profile: ExportProfile) -> Result<()> {
    let mut result = export_target(output, profile)?;
    let parent = result.path().parent().ok_or("Missing export folder")?;
    encoders::verify_spool(input)?;
    match profile.codec {
        Codec::Wav(_) => encoders::convert_pcm(input, result.path(), profile, "RF64", false)?,
        Codec::M4a(kbps) => encoders::aac(input, result.path(), profile, kbps)?,
        Codec::Mp3(kbps) => {
            let pcm = NamedTempFile::new_in(parent)?;
            encoders::convert_pcm(input, pcm.path(), profile, "caff", true)?;
            encoders::mp3_spool(pcm.path(), result.as_file_mut(), profile, kbps)?;
        }
        Codec::Flac(_) => {
            let pcm = NamedTempFile::new_in(parent)?;
            encoders::convert_pcm(input, pcm.path(), profile, "caff", false)?;
            encoders::flac_spool(pcm.path(), result.path())?;
        }
    }
    encoders::verify(result.path(), profile)?;
    publish_export(result, output)
}

fn export_target(output: &Path, profile: ExportProfile) -> Result<NamedTempFile> {
    if !output
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(profile.codec.extension()))
    {
        return Err("Output extension does not match the export profile".into());
    }
    if output.try_exists()? {
        return Err("The output already exists".into());
    }
    let parent = output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Ok(NamedTempFile::new_in(parent)?)
}

fn publish_export(result: NamedTempFile, output: &Path) -> Result<()> {
    // Reopen by path because an encoder can replace the temporary directory entry.
    File::open(result.path())?.sync_all()?;
    result.persist_noclobber(output)?;
    Ok(())
}

fn prepare_pcm(input: &Path, output: &NamedTempFile, profile: ExportProfile) -> Result<()> {
    let mut reader = hound::WavReader::open(input)?;
    let source = reader.spec();
    let frames = reader.duration();
    if frames == 0
        || !(1..=2).contains(&source.channels)
        || !(8_000..=384_000).contains(&source.sample_rate)
        || frames > source.sample_rate * MAX_PROBE_SECONDS
        || !reader.len().is_multiple_of(u32::from(source.channels))
    {
        return Err(
            "Input is outside the probe limit of 60 seconds and one or two PCM channels".into(),
        );
    }
    let convert_rate = source.sample_rate != profile.rate;
    let parent = output
        .path()
        .parent()
        .ok_or("Missing temporary file directory")?;
    let intermediate = convert_rate
        .then(|| NamedTempFile::new_in(parent))
        .transpose()?;
    let writable = intermediate.as_ref().unwrap_or(output);
    let mut writer = hound::WavWriter::new(
        BufWriter::new(writable.reopen()?),
        hound::WavSpec {
            channels: profile.channels,
            sample_rate: source.sample_rate,
            bits_per_sample: if convert_rate {
                32
            } else {
                profile.codec.input_bits()
            },
            sample_format: if convert_rate {
                hound::SampleFormat::Float
            } else {
                hound::SampleFormat::Int
            },
        },
    )?;
    let mut samples: Box<dyn Iterator<Item = Result<f64>>> =
        match (source.sample_format, source.bits_per_sample) {
            (hound::SampleFormat::Int, bits @ (16 | 24 | 32)) => {
                let scale = (1_i64 << (bits - 1)) as f64;
                Box::new(
                    reader
                        .samples::<i32>()
                        .map(move |value| Ok(f64::from(value?) / scale)),
                )
            }
            (hound::SampleFormat::Float, 32) => {
                Box::new(reader.samples::<f32>().map(|value| Ok(f64::from(value?))))
            }
            _ => return Err("Unsupported source PCM bit depth".into()),
        };
    let scale = (1_i32 << (profile.codec.input_bits() - 1)) as f64;
    let mut write = |sample: f64| -> Result<()> {
        if !sample.is_finite() {
            return Err("Input WAV contains a non-finite sample".into());
        }
        if convert_rate {
            writer.write_sample(sample as f32)?;
        } else {
            let value = (sample * scale).round().clamp(-scale, scale - 1.0);
            writer.write_sample(value as i32)?;
        }
        Ok(())
    };
    for _ in 0..frames {
        let left = samples.next().ok_or("Truncated source WAV")??;
        let right = if source.channels == 2 {
            samples.next().ok_or("Truncated source WAV")??
        } else {
            left
        };
        if profile.channels == 1 {
            write(left * 0.5 + right * 0.5)?;
        } else {
            write(left)?;
            write(right)?;
        }
    }
    writer.finalize()?;
    if let Some(intermediate) = intermediate {
        encoders::resample(intermediate.path(), output.path(), profile)?;
    } else if profile.codec.input_bits() == 24 && (frames * u32::from(profile.channels)) % 2 == 1 {
        // Hound leaves the final data chunk unpadded when it contains an odd number of bytes.
        // Keep its data size unchanged and include the trailing pad byte in the RIFF size.
        let mut file = output.reopen()?;
        let length = file.seek(SeekFrom::End(0))?;
        file.write_all(&[0])?;
        file.seek(SeekFrom::Start(4))?;
        file.write_all(&u32::try_from(length - 7)?.to_le_bytes())?;
    }
    Ok(())
}

fn verify_pcm(path: &Path, profile: ExportProfile) -> Result<()> {
    let reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if reader.duration() == 0
        || spec.sample_rate != profile.rate
        || spec.channels != profile.channels
        || spec.bits_per_sample != profile.codec.input_bits()
        || spec.sample_format != hound::SampleFormat::Int
    {
        return Err(format!("Unexpected PCM output format: {spec:?}").into());
    }
    Ok(())
}
