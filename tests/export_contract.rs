#![cfg(target_os = "macos")]

use audionote::export::{ExportProfile, export_file, export_spool};
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
    process::Command,
};

fn options(args: &[&str]) -> Vec<String> {
    args.iter().map(ToString::to_string).collect()
}

#[test]
fn unsupported_profile_is_rejected_before_export() {
    for (name, args) in [
        ("out.wma", vec![]),
        ("out.wav", vec!["--rate", "96000"]),
        ("out.wav", vec!["--bits", "32"]),
        ("out.flac", vec!["--kbps", "128"]),
        ("out.m4a", vec!["--channels", "1", "--kbps", "256"]),
        ("out.mp3", vec!["--channels", "2", "--kbps", "96"]),
        ("out.wav", vec!["--rate", "48000", "--rate", "44100"]),
    ] {
        assert!(
            ExportProfile::parse(Path::new(name), &options(&args)).is_err(),
            "{name} {args:?}"
        );
    }
}

#[test]
fn wav_export_converts_mono_and_respects_existing_destination() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.wav");
    let output = dir.path().join("record.wav");
    let mut writer = hound::WavWriter::create(
        &input,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    for _ in 0..4800 {
        writer.write_sample(4_194_304_i32).unwrap();
        writer.write_sample(0_i32).unwrap();
    }
    writer.finalize().unwrap();
    let profile =
        ExportProfile::parse(&output, &options(&["--channels", "1", "--bits", "16"])).unwrap();
    export_file(&input, &output, profile).unwrap();
    let mut result = hound::WavReader::open(&output).unwrap();
    assert_eq!(result.spec().channels, 1);
    assert_eq!(result.spec().bits_per_sample, 16);
    let samples = result
        .samples::<i16>()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(samples, vec![8192; 4800]);
    let before = fs::read(&output).unwrap();
    assert!(export_file(&input, &output, profile).is_err());
    assert_eq!(fs::read(output).unwrap(), before);
}

#[test]
fn wav_mono_odd_data_is_padded_and_truncated_input_is_not_published() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.wav");
    let output = dir.path().join("output.wav");
    let mut writer = hound::WavWriter::create(
        &input,
        hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    writer.write_sample(123_i32).unwrap();
    writer.finalize().unwrap();
    let profile = ExportProfile::parse(&output, &options(&["--channels", "1"])).unwrap();
    export_file(&input, &output, profile).unwrap();
    let bytes = fs::read(&output).unwrap();
    assert_eq!(bytes.len() % 2, 0);
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
        bytes.len() - 8
    );
    assert_eq!(
        hound::WavReader::open(output)
            .unwrap()
            .samples::<i32>()
            .next()
            .unwrap()
            .unwrap(),
        123
    );

    fs::OpenOptions::new()
        .write(true)
        .open(&input)
        .unwrap()
        .set_len(68)
        .unwrap();
    let invalid = dir.path().join("invalid.wav");
    assert!(export_file(&input, &invalid, profile).is_err());
    assert!(!invalid.exists());
}

fn write_float_caf(path: &Path, seconds: u32, samples: &[f32]) {
    let rate = 8_000_u32;
    let channels = samples.len() as u32;
    let bytes_per_frame = 4 * channels;
    let frame_count = seconds * rate;
    let mut writer = BufWriter::new(fs::File::create(path).unwrap());
    writer.write_all(b"caff\0\x01\0\0desc").unwrap();
    writer.write_all(&32_u64.to_be_bytes()).unwrap();
    writer.write_all(&f64::from(rate).to_be_bytes()).unwrap();
    writer.write_all(b"lpcm").unwrap();
    for value in [3, bytes_per_frame, 1, channels, 32] {
        writer.write_all(&value.to_be_bytes()).unwrap();
    }
    writer.write_all(b"data").unwrap();
    writer
        .write_all(&((u64::from(frame_count) * u64::from(bytes_per_frame)) + 4).to_be_bytes())
        .unwrap();
    writer.write_all(&[0; 4]).unwrap();
    for _ in 0..frame_count {
        for sample in samples {
            writer.write_all(&sample.to_le_bytes()).unwrap();
        }
    }
    writer.flush().unwrap();
}

fn file_duration(path: &Path) -> f64 {
    let info = Command::new("/usr/bin/afinfo")
        .args(["-x", "-r"])
        .arg(path)
        .output()
        .unwrap();
    assert!(info.status.success());
    String::from_utf8(info.stdout)
        .unwrap()
        .split_once("<duration units=\"sec\">")
        .unwrap()
        .1
        .split_once("</duration>")
        .unwrap()
        .0
        .parse()
        .unwrap()
}

#[test]
fn desktop_spool_exports_each_codec_beyond_the_probe_limit() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("recording.caf");
    write_float_caf(&input, 61, &[0.125, 0.375]);
    for extension in ["wav", "m4a", "mp3", "flac"] {
        let output = dir.path().join(format!("output.{extension}"));
        let profile =
            ExportProfile::parse(&output, &options(&["--rate", "44100", "--channels", "1"]))
                .unwrap();
        export_spool(&input, &output, profile).unwrap_or_else(|err| panic!("{extension}: {err}"));
        assert!(output.metadata().unwrap().len() > 256);
        assert!(input.exists());
        assert!(export_spool(&input, &output, profile).is_err());
        let duration = file_duration(&output);
        assert!((duration - 61.0).abs() < 0.1, "{extension}: {duration}");

        if extension == "wav" {
            let mut reader = hound::WavReader::open(&output).unwrap();
            assert_eq!(reader.duration(), 61 * 44_100);
            assert_eq!(reader.spec().bits_per_sample, 24);
            // Look past the resampler's boundary transient.
            let sample = reader.samples::<i32>().nth(2048).unwrap().unwrap();
            assert!((sample - 2_097_152).abs() < 128, "{sample}");
        }
    }
}

#[test]
fn stereo_mp3_export_keeps_every_sample_across_encoder_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("input.wav");
    let output = dir.path().join("output.mp3");
    let mut writer = hound::WavWriter::create(
        &input,
        hound::WavSpec {
            channels: 2,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        },
    )
    .unwrap();
    // Two seconds span many encoder blocks, so a sample lost per block misaligns the channels.
    for _ in 0..96_000 {
        writer.write_sample(4_000_i16).unwrap();
        writer.write_sample(-4_000_i16).unwrap();
    }
    writer.finalize().unwrap();
    let profile = ExportProfile::parse(&output, &options(&["--rate", "48000"])).unwrap();
    export_file(&input, &output, profile).unwrap();
    let duration = file_duration(&output);
    assert!((duration - 2.0).abs() < 0.08, "{duration}");
}
