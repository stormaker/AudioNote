use super::{
    Capture, CaptureStats, Control, Progress, Result, mic, notify, quantize_24, stopped, tap,
};
use audionote::mix::{Anchor, TimedPcm, available_mix_frames, prepare_mix};
use cpal::traits::StreamTrait;
use ringbuf::traits::*;
use std::{
    io::BufWriter,
    sync::{Arc, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

const OUTPUT_RATE: u32 = 48_000;

struct Track {
    samples: Vec<f32>,
    stamps: Vec<Anchor>,
    max_samples: usize,
    peak: f32,
}

impl Track {
    fn new<T>(capture: &Capture<T>, duration: Duration) -> Result<Self> {
        if !(1..=2).contains(&capture.channels) || capture.rate > 96_000 {
            return Err(
                "Dual capture currently supports one or two input channels at up to 96 kHz".into(),
            );
        }
        let max_samples = (duration.as_secs() as usize + 2)
            * capture.rate as usize
            * usize::from(capture.channels);
        Ok(Self {
            samples: Vec::with_capacity(max_samples),
            stamps: Vec::new(),
            max_samples,
            peak: 0.0,
        })
    }

    fn drain<T>(&mut self, source: &mut Capture<T>, name: &str, buffer: &mut [f32]) -> Result<()> {
        check_input(&source.stats, name)?;
        while let Some(anchor) = source.stamps.try_pop() {
            self.stamps.push(anchor);
        }
        let count = source.consumer.pop_slice(buffer);
        if self.samples.len() + count > self.max_samples {
            return Err(format!("{name} exceeded the synchronized capture window").into());
        }
        self.peak = buffer[..count]
            .iter()
            .fold(self.peak, |peak, sample| peak.max(sample.abs()));
        self.samples.extend_from_slice(&buffer[..count]);
        Ok(())
    }

    fn last_received(&self, channels: u16) -> Option<u64> {
        let frames = (self.samples.len() / usize::from(channels)) as u64;
        self.stamps
            .iter()
            .rev()
            .find(|stamp| stamp.frame < frames)
            .map(|stamp| stamp.host_ns)
    }

    fn into_pcm(self, rate: u32, channels: u16) -> Result<TimedPcm> {
        let frames = (self.samples.len() / usize::from(channels)) as u64;
        let captured = self.stamps.partition_point(|stamp| stamp.frame < frames);
        Ok(TimedPcm::new(
            self.samples,
            channels,
            rate,
            &self.stamps[..captured],
        )?)
    }
}

fn check_input(stats: &CaptureStats, name: &str) -> Result<()> {
    if stats.bad_buffer.load(Relaxed)
        || stats.dropped.load(Relaxed) != 0
        || stats.stamp_gap.load(Relaxed)
    {
        return Err(format!("{name} stopped or lost samples or timestamps").into());
    }
    Ok(())
}

pub(super) fn capture_mix(
    scope: tap::Scope,
    device: &str,
    duration: Duration,
    draft: &tempfile::NamedTempFile,
    control: Option<&Control>,
) -> Result<u64> {
    // Resolve and authorize the requested microphone before starting either capture stream.
    let mut mic = mic::prepare(device)?;
    if stopped(control) {
        return Err("Recording was canceled".into());
    }
    let mut sound = tap::open(scope)?;
    if stopped(control) {
        return Err("Recording was canceled".into());
    }
    let mut mic_pcm = Track::new(&mic, duration)?;
    let mut sound_pcm = Track::new(&sound, duration)?;
    mic.stream.play()?;
    let start_wait = Instant::now();
    let deadline = start_wait + duration + Duration::from_secs(3);
    let mut buffer = [0.0; 8192];
    let mut initial_offset = None;
    let mut meter_time = Instant::now();
    loop {
        if stopped(control) {
            break;
        }
        sound_pcm.drain(&mut sound, "Mac sound", &mut buffer)?;
        mic_pcm.drain(&mut mic, "Microphone", &mut buffer)?;
        if let (Some(first_sound), Some(first_mic)) =
            (sound_pcm.stamps.first(), mic_pcm.stamps.first())
        {
            let delta = i128::from(first_mic.host_ns) - i128::from(first_sound.host_ns);
            if delta.unsigned_abs() > 800_000_000 {
                return Err("The two sources did not start within the same capture window".into());
            }
            if initial_offset.replace(delta).is_none() {
                notify(control, Progress::Recording);
            }
            if meter_time.elapsed() >= Duration::from_millis(100) {
                notify(
                    control,
                    Progress::Meters {
                        mac: std::mem::take(&mut sound_pcm.peak),
                        mic: std::mem::take(&mut mic_pcm.peak),
                    },
                );
                meter_time = Instant::now();
            }
            let end = first_sound.host_ns.max(first_mic.host_ns)
                + duration.as_nanos() as u64
                + 80_000_000;
            if sound_pcm
                .last_received(sound.channels)
                .is_some_and(|last| last >= end)
                && mic_pcm
                    .last_received(mic.channels)
                    .is_some_and(|last| last >= end)
            {
                break;
            }
        }
        if Instant::now() >= deadline {
            return Err(
                "Timed out waiting for overlapping PCM and host timestamps from both sources"
                    .into(),
            );
        }
        if initial_offset.is_none() && start_wait.elapsed() > Duration::from_secs(2) {
            return Err("One source did not supply a valid first capture timestamp".into());
        }
        thread::sleep(Duration::from_millis(3));
    }
    let (sound_rate, sound_channels) = (sound.rate, sound.channels);
    let (mic_rate, mic_channels) = (mic.rate, mic.channels);
    let sound_stats = Arc::clone(&sound.stats);
    let mic_stats = Arc::clone(&mic.stats);
    drop(sound);
    drop(mic);
    check_input(&sound_stats, "Mac sound")?;
    check_input(&mic_stats, "Microphone")?;

    if initial_offset.is_none() {
        return Err("Recording was canceled before both sources started".into());
    }
    notify(control, Progress::Saving);
    let sound_pcm = sound_pcm.into_pcm(sound_rate, sound_channels)?;
    let mic_pcm = mic_pcm.into_pcm(mic_rate, mic_channels)?;
    let mut output_frames = duration.as_secs() * u64::from(OUTPUT_RATE);
    if stopped(control) {
        output_frames = output_frames.min(available_mix_frames(&sound_pcm, &mic_pcm, OUTPUT_RATE));
    }
    let mixed = prepare_mix(&sound_pcm, &mic_pcm, OUTPUT_RATE, output_frames)?;
    let mut output = hound::WavWriter::new(
        BufWriter::new(draft.reopen()?),
        hound::WavSpec {
            channels: 2,
            sample_rate: OUTPUT_RATE,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    let mut peak = 0.0_f32;
    for frame in mixed {
        for value in frame {
            peak = peak.max(value.abs());
            output.write_sample(quantize_24(value))?;
        }
    }
    output.finalize()?;
    draft.as_file().sync_all()?;
    println!(
        "Mix: {output_frames} aligned stereo frames at {OUTPUT_RATE} Hz, peak {peak:.5}. First mic timestamp minus first Mac timestamp: {:.3} ms. Fitted rates: Mac {:.3} Hz, mic {:.3} Hz.",
        initial_offset.unwrap_or_default() as f64 / 1e6,
        sound_pcm.rate(),
        mic_pcm.rate()
    );
    Ok(output_frames * 1000 / u64::from(OUTPUT_RATE))
}
