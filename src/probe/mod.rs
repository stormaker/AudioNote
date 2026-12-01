mod continuous;
mod dual;
pub(crate) mod mic;
pub(crate) mod monitor;
pub(crate) mod tap;

use audionote::{
    AppScope,
    export::{ExportProfile, export_file},
    mix::Anchor,
    resolve_app,
};
use ringbuf::{HeapCons, HeapProd, HeapRb, traits::*};
use std::{
    error::Error,
    io::BufWriter,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
    },
    thread,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const USAGE: &str = "AudioNote · Rust capture probe\n\
  audionote list-apps\n\
  audionote list-playing\n\
  audionote mic-status\n\
  audionote request-mic\n\
  audionote list-mics\n\
  audionote record-system <seconds> <output> [export options]\n\
  audionote record-app <pid> <seconds> <output> [export options]\n\
  audionote record-mic <default|device-id> <seconds> <output> [export options]\n\
  audionote record-mix <system|pid> <default|device-id> <seconds> <output> [export options]\n\
  audionote export-wav <input.wav> <output> [export options]\n\
Use until-stop instead of seconds for continuous recording.\n\
Output: .wav, .m4a, .mp3, .flac. Export options: --rate Hz --channels 1|2 --bits 16|24 or --kbps rate.";

#[derive(Default)]
struct CaptureStats {
    dropped: AtomicU64,
    bad_buffer: AtomicBool,
    capture_time: AtomicU64,
    stamp_gap: AtomicBool,
}

struct InputQueue {
    producer: HeapProd<f32>,
    stamps: HeapProd<Anchor>,
    frames: u64,
    stats: Arc<CaptureStats>,
    channels: usize,
}

impl InputQueue {
    fn write(&mut self, samples: &[f32], time_ns: u64) {
        let length = self.available_samples(samples.len(), time_ns);
        self.producer.push_slice(&samples[..length]);
    }

    fn write_i16(&mut self, samples: &[i16], time_ns: u64) {
        let length = self.available_samples(samples.len(), time_ns);
        self.producer.push_iter(
            samples[..length]
                .iter()
                .map(|&value| f32::from(value) / 32_768.0),
        );
    }

    fn available_samples(&mut self, samples: usize, time_ns: u64) -> usize {
        if !samples.is_multiple_of(self.channels) {
            self.stats.bad_buffer.store(true, Relaxed);
            return 0;
        }
        let available = self.producer.vacant_len();
        let length = samples.min(available - available % self.channels);
        self.stats
            .dropped
            .fetch_add(((samples - length) / self.channels) as u64, Relaxed);
        if samples != 0 {
            if time_ns == 0
                || self
                    .stamps
                    .try_push(Anchor {
                        frame: self.frames,
                        host_ns: time_ns,
                    })
                    .is_err()
            {
                self.stats.stamp_gap.store(true, Relaxed);
            }
            self.frames += (samples / self.channels) as u64;
        }
        if time_ns > 0 && samples != 0 {
            let _ = self
                .stats
                .capture_time
                .compare_exchange(0, time_ns, Relaxed, Relaxed);
        }
        length
    }
}

struct Capture<T> {
    stream: T,
    consumer: HeapCons<f32>,
    stamps: HeapCons<Anchor>,
    stats: Arc<CaptureStats>,
    rate: u32,
    channels: u16,
}

struct InputConsumer {
    pcm: HeapCons<f32>,
    stamps: HeapCons<Anchor>,
}

fn queue(rate: u32, channels: u16) -> Result<(InputQueue, InputConsumer)> {
    if !(8_000..=384_000).contains(&rate) || !(1..=32).contains(&channels) {
        return Err("Unsupported input sample rate or channel count".into());
    }
    let (producer, consumer) = HeapRb::new(rate as usize * channels as usize).split();
    let (stamps, stamp_reader) = HeapRb::new(8192).split();
    let stats = Arc::new(CaptureStats::default());
    Ok((
        InputQueue {
            producer,
            stamps,
            frames: 0,
            stats,
            channels: channels.into(),
        },
        InputConsumer {
            pcm: consumer,
            stamps: stamp_reader,
        },
    ))
}

#[derive(Clone, Copy)]
pub(crate) enum Progress {
    Recording,
    Meters { mac: f32, mic: f32 },
    Saving,
}

pub(crate) struct Control {
    pub stop: AtomicBool,
    pub update: Box<dyn Fn(Progress) + Send + Sync>,
}

fn stopped(control: Option<&Control>) -> bool {
    control.is_some_and(|control| control.stop.load(Relaxed))
}

fn notify(control: Option<&Control>, event: Progress) {
    if let Some(control) = control {
        (control.update)(event);
    }
}

pub(crate) enum Source<'a> {
    System,
    App(i32),
    Mic(&'a str),
    Mix { pid: Option<i32>, device: &'a str },
}

pub fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [] => println!("{USAGE}"),
        [flag] if flag == "--help" || flag == "-h" => println!("{USAGE}"),
        [command] if command == "list-apps" || command == "list-playing" => {
            for process in tap::processes()? {
                if command == "list-playing" && !tap::is_playing(&process) {
                    continue;
                }
                println!("{}\t{}", process.pid, process.bundle_id);
            }
        }
        [command] if command == "list-mics" => mic::list()?,
        [command] if command == "mic-status" => mic::permission_status()?,
        [command] if command == "request-mic" => {
            mic::authorize()?;
            mic::permission_status()?;
        }
        [command, seconds, path, options @ ..] if command == "record-system" => {
            record(Source::System, seconds, Path::new(path), options, None)?;
        }
        [command, pid, seconds, path, options @ ..] if command == "record-app" => {
            record(
                Source::App(pid.parse()?),
                seconds,
                Path::new(path),
                options,
                None,
            )?;
        }
        [command, device, seconds, path, options @ ..] if command == "record-mic" => {
            record(Source::Mic(device), seconds, Path::new(path), options, None)?;
        }
        [command, target, device, seconds, path, options @ ..] if command == "record-mix" => {
            let pid = (target != "system").then(|| target.parse()).transpose()?;
            record(
                Source::Mix { pid, device },
                seconds,
                Path::new(path),
                options,
                None,
            )?;
        }
        [command, input, output, options @ ..] if command == "export-wav" => {
            let output = Path::new(output);
            let profile = ExportProfile::parse(output, options)?;
            export_file(Path::new(input), output, profile)?;
            println!("Saved {}", output.display());
        }
        _ => return Err(format!("Unrecognized arguments.\n{USAGE}").into()),
    }
    Ok(())
}

pub(crate) fn record(
    source: Source<'_>,
    seconds: &str,
    path: &Path,
    options: &[String],
    control: Option<&Control>,
) -> Result<u64> {
    if seconds == "until-stop" && control.is_none() {
        let control = Arc::new(Control {
            stop: AtomicBool::new(false),
            update: Box::new(|event| match event {
                Progress::Recording => eprintln!("Recording. Press Return to stop and save."),
                Progress::Saving => eprintln!("Saving…"),
                Progress::Meters { .. } => {}
            }),
        });
        let release = Arc::clone(&control);
        thread::spawn(move || {
            let _ = std::io::stdin().read_line(&mut String::new());
            release.stop.store(true, Relaxed);
        });
        let duration = record_continuous(source, None, path, options, &control)?;
        println!("Saved {} ({} ms)", path.display(), duration);
        return Ok(duration);
    }
    let seconds: u64 = seconds.parse()?;
    if !(1..=60).contains(&seconds) {
        return Err("Probe duration must be between 1 and 60 seconds".into());
    }
    let profile = ExportProfile::parse(path, options)?;
    // Preserve native 24-bit WAV for existing one-shot commands with no export options.
    let native_wav = options.is_empty()
        && path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"));
    if path.try_exists()? {
        return Err("The output already exists".into());
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let draft = tempfile::Builder::new()
        .prefix(".audionote-recovery-")
        .suffix(".wav")
        .tempfile_in(parent)?;
    let duration = Duration::from_secs(seconds);
    if stopped(control) {
        return Err("Recording was canceled".into());
    }
    let millis = match source {
        Source::System => capture_pcm(
            tap::open(mac_scope(None)?)?,
            duration,
            &draft,
            control,
            false,
        ),
        Source::App(pid) => capture_pcm(
            tap::open(mac_scope(Some(pid))?)?,
            duration,
            &draft,
            control,
            false,
        ),
        Source::Mic(device) => {
            let capture = mic::prepare(device)?;
            if stopped(control) {
                return Err("Recording was canceled".into());
            }
            use cpal::traits::StreamTrait;
            capture.stream.play()?;
            capture_pcm(capture, duration, &draft, control, true)
        }
        Source::Mix { pid, device } => {
            dual::capture_mix(mac_scope(pid)?, device, duration, &draft, control)
        }
    }?;
    notify(control, Progress::Saving);
    if native_wav {
        if let Err(error) = draft.persist_noclobber(path) {
            return Err(keep_recovery(error.file, &error.error));
        }
    } else if let Err(error) = export_file(draft.path(), path, profile) {
        return Err(keep_recovery(draft, error.as_ref()));
    }
    println!("Saved {}", path.display());
    Ok(millis)
}

pub(crate) fn record_continuous(
    source: Source<'_>,
    expected_app_object: Option<u32>,
    path: &Path,
    options: &[String],
    control: &Control,
) -> Result<u64> {
    continuous::record(source, expected_app_object, path, options, control)
}

pub(crate) fn request_system_permission() -> Result<()> {
    drop(tap::open(mac_scope(None)?)?);
    Ok(())
}

fn mac_scope(pid: Option<i32>) -> Result<tap::Scope> {
    pinned_mac_scope(pid, None)
}

pub(crate) fn pinned_mac_scope(
    pid: Option<i32>,
    expected_object: Option<u32>,
) -> Result<tap::Scope> {
    let processes = tap::processes()?;
    if let Some(pid) = pid {
        let handles: Vec<_> = processes
            .into_iter()
            .map(|item| (item.pid, item.object))
            .collect();
        let Some(AppScope::Only(object)) = resolve_app(pid, &handles) else {
            return Err(format!(
                "No Core Audio process for PID {pid}. Start playback and run list-apps."
            )
            .into());
        };
        if expected_object.is_some_and(|expected| expected != object) {
            return Err("The selected application audio process changed. Select it again.".into());
        }
        return Ok(tap::Scope::Process(object));
    }
    let own_pid = std::process::id() as i32;
    let exclude = processes
        .into_iter()
        .find(|item| item.pid == own_pid)
        .map(|item| item.object);
    Ok(tap::Scope::System { exclude })
}

fn quantize_24(value: f32) -> i32 {
    (f64::from(value.clamp(-1.0, 1.0)) * 8_388_608.0)
        .round()
        .clamp(-8_388_608.0, 8_388_607.0) as i32
}

fn keep_recovery(draft: tempfile::NamedTempFile, error: &dyn Error) -> Box<dyn Error> {
    match draft.keep() {
        Ok((_, path)) => format!("{error}. Recovery PCM: {}", path.display()).into(),
        Err(keep_error) => format!("{error}. Could not keep recovery PCM: {keep_error}").into(),
    }
}

fn capture_pcm<T>(
    capture: Capture<T>,
    duration: Duration,
    draft: &tempfile::NamedTempFile,
    control: Option<&Control>,
    microphone: bool,
) -> Result<u64> {
    let Capture {
        stream,
        mut consumer,
        mut stamps,
        stats,
        rate,
        channels,
    } = capture;
    let mut writer = hound::WavWriter::new(
        BufWriter::new(draft.reopen()?),
        hound::WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 24,
            sample_format: hound::SampleFormat::Int,
        },
    )?;
    let limit = duration.as_secs() * u64::from(rate) * u64::from(channels);
    let deadline = Instant::now() + duration + Duration::from_secs(2);
    let mut buffer = [0.0; 8192];
    let mut samples = 0;
    let mut peak = 0.0_f32;
    let mut meter_peak = 0.0_f32;
    let mut meter_time = Instant::now();
    while samples < limit && Instant::now() < deadline && !stopped(control) {
        while stamps.try_pop().is_some() {}
        if stats.bad_buffer.load(Relaxed) {
            return Err("Capture stopped due to an invalid buffer or a device error".into());
        }
        let count = (limit - samples).min(buffer.len() as u64) as usize;
        let whole_frames = count - count % usize::from(channels);
        let count = consumer.pop_slice(&mut buffer[..whole_frames]);
        if count == 0 {
            thread::sleep(Duration::from_millis(4));
        } else if samples == 0 {
            notify(control, Progress::Recording);
        }
        for value in &buffer[..count] {
            if !value.is_finite() {
                return Err("Input contained a non-finite sample".into());
            }
            peak = peak.max(value.abs());
            meter_peak = meter_peak.max(value.abs());
            writer.write_sample(quantize_24(*value))?;
        }
        samples += count as u64;
        if meter_time.elapsed() >= Duration::from_millis(100) {
            let (mac, mic) = if microphone {
                (0.0, meter_peak)
            } else {
                (meter_peak, 0.0)
            };
            notify(control, Progress::Meters { mac, mic });
            meter_peak = 0.0;
            meter_time = Instant::now();
        }
    }
    drop(stream);
    let dropped = stats.dropped.load(Relaxed);
    if samples == 0 && stopped(control) {
        return Err("Recording was canceled".into());
    }
    if (samples != limit && !stopped(control)) || dropped != 0 || stats.bad_buffer.load(Relaxed) {
        return Err(format!("Incomplete capture: {samples}/{limit} samples, {dropped} dropped frames. Check the selected source and macOS permissions.").into());
    }
    writer.finalize()?;
    draft.as_file().sync_all()?;
    println!(
        "Capture: {} Hz, {} ch, {} frames, peak {:.5}, first capture timestamp {} ns (0 if unavailable)",
        rate,
        channels,
        samples / u64::from(channels),
        peak,
        stats.capture_time.load(Relaxed)
    );
    if peak == 0.0 {
        eprintln!(
            "All samples were silent. This run does not establish that the selected source was audible or authorized."
        );
    }
    Ok(samples / u64::from(channels) * 1000 / u64::from(rate))
}
