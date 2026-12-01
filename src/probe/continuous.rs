use super::{
    Capture, Control, Progress, Result, Source, keep_recovery, mic, notify, pinned_mac_scope,
    stopped, tap,
};
use audionote::{
    export::{ExportProfile, export_spool},
    mix::{Anchor, RESAMPLE_RADIUS, SincResampler},
};
use cpal::traits::StreamTrait;
use ringbuf::{HeapCons, traits::*};
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufWriter, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, atomic::Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const MIX_RATE: u32 = 48_000;
const NO_INPUT_TIMEOUT: Duration = Duration::from_secs(3);

struct Caf {
    writer: BufWriter<File>,
    channels: u16,
    rate: u32,
    samples: u64,
}

impl Caf {
    fn new(file: &NamedTempFile, rate: u32, channels: u16) -> Result<Self> {
        if !matches!(channels, 1 | 2) {
            return Err("录音输入目前支持单声道或立体声".into());
        }
        let mut writer = BufWriter::with_capacity(64 * 1024, file.reopen()?);
        writer.write_all(b"caff\0\x01\0\0desc")?;
        writer.write_all(&32_u64.to_be_bytes())?;
        writer.write_all(&f64::from(rate).to_be_bytes())?;
        writer.write_all(b"lpcm")?;
        // CAF format flags use bit 0 for float and bit 1 for little endian.
        for field in [3, u32::from(channels) * 4, 1, u32::from(channels), 32] {
            writer.write_all(&field.to_be_bytes())?;
        }
        writer.write_all(b"data")?;
        writer.write_all(&(-1_i64).to_be_bytes())?;
        writer.write_all(&0_u32.to_be_bytes())?;
        Ok(Self {
            writer,
            rate,
            channels,
            samples: 0,
        })
    }

    fn write(&mut self, samples: &[f32]) -> Result<()> {
        if samples.iter().any(|sample| !sample.is_finite()) {
            return Err("音源返回了无效的 PCM 样本".into());
        }
        // Both supported macOS architectures are little endian. The view is read-only.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                samples.as_ptr().cast::<u8>(),
                std::mem::size_of_val(samples),
            )
        };
        self.writer.write_all(bytes)?;
        self.samples += samples.len() as u64;
        Ok(())
    }

    fn finish(mut self) -> Result<u64> {
        if self.samples == 0 {
            return Err("Recording was canceled before audio arrived".into());
        }
        let bytes = self
            .samples
            .checked_mul(4)
            .and_then(|size| size.checked_add(4))
            .ok_or("CAF 数据超过可表示的范围")?;
        self.writer.seek(SeekFrom::Start(56))?;
        self.writer
            .write_all(&i64::try_from(bytes)?.to_be_bytes())?;
        self.writer.flush()?;
        self.writer.get_ref().sync_all()?;
        let frames = self.samples / u64::from(self.channels);
        Ok((u128::from(frames) * 1000 / u128::from(self.rate)) as u64)
    }
}

pub(super) fn record(
    source: Source<'_>,
    expected_app_object: Option<u32>,
    output: &Path,
    options: &[String],
    control: &Control,
) -> Result<u64> {
    let profile = ExportProfile::parse(output, options)?;
    if output.try_exists()? {
        return Err("保存位置已有同名文件".into());
    }
    let parent = output
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let draft = tempfile::Builder::new()
        .prefix(".audionote-recovery-")
        .suffix(".caf")
        .tempfile_in(parent)?;
    if stopped(Some(control)) {
        return Err("Recording was canceled".into());
    }
    let millis = match source {
        Source::System => capture_single(
            tap::open(pinned_mac_scope(None, None)?)?,
            &draft,
            control,
            false,
        ),
        Source::App(pid) => capture_single(
            tap::open(pinned_mac_scope(Some(pid), expected_app_object)?)?,
            &draft,
            control,
            false,
        ),
        Source::Mic(device) => {
            let capture = mic::prepare(device)?;
            if stopped(Some(control)) {
                return Err("Recording was canceled".into());
            }
            capture.stream.play()?;
            capture_single(capture, &draft, control, true)
        }
        Source::Mix { pid, device } => {
            let mic = mic::prepare(device)?;
            if stopped(Some(control)) {
                return Err("Recording was canceled".into());
            }
            let mac = tap::open(pinned_mac_scope(pid, expected_app_object)?)?;
            if stopped(Some(control)) {
                return Err("Recording was canceled".into());
            }
            mic.stream.play()?;
            capture_pair(mac, mic, &draft, control)
        }
    };
    let millis = match millis {
        Ok(value) => value,
        Err(error)
            if !error.to_string().starts_with("Recording was canceled")
                && draft
                    .as_file()
                    .metadata()
                    .is_ok_and(|value| value.len() > 68) =>
        {
            return Err(keep_recovery(draft, error.as_ref()));
        }
        Err(error) => return Err(error),
    };
    notify(Some(control), Progress::Saving);
    if let Err(error) = export_spool(draft.path(), output, profile) {
        return Err(keep_recovery(draft, error.as_ref()));
    }
    Ok(millis)
}

fn capture_single<T>(
    mut capture: Capture<T>,
    file: &NamedTempFile,
    control: &Control,
    microphone: bool,
) -> Result<u64> {
    let mut caf = Caf::new(file, capture.rate, capture.channels)?;
    let mut samples = [0.0; 8192];
    let mut peak: f32 = 0.0;
    let mut last_input = Instant::now();
    let mut last_meter = last_input;
    let result = loop {
        if capture.stats.bad_buffer.load(Relaxed) || capture.stats.dropped.load(Relaxed) != 0 {
            break Err("录音输入中断或数据丢失");
        }
        while capture.stamps.try_pop().is_some() {}
        let count = capture.consumer.pop_slice(&mut samples);
        if count != 0 {
            if caf.samples == 0 && !stopped(Some(control)) {
                notify(Some(control), Progress::Recording);
            }
            caf.write(&samples[..count])?;
            last_input = Instant::now();
            peak = samples[..count]
                .iter()
                .fold(peak, |acc, value| acc.max(value.abs()));
        }
        if stopped(Some(control)) {
            break Ok(());
        }
        if last_input.elapsed() > NO_INPUT_TIMEOUT {
            break Err("所选音源停止发送音频数据");
        }
        if last_meter.elapsed() >= Duration::from_millis(100) {
            let (mac, mic) = if microphone { (0.0, peak) } else { (peak, 0.0) };
            notify(Some(control), Progress::Meters { mac, mic });
            peak = 0.0;
            last_meter = Instant::now();
        }
        if count == 0 {
            thread::sleep(Duration::from_millis(4));
        }
    };
    drop(capture.stream);
    if caf.samples != 0 {
        let duration = caf.finish()?;
        result?;
        Ok(duration)
    } else {
        result?;
        Err("Recording was canceled before audio arrived".into())
    }
}

struct Receiver {
    rate: u32,
    channels: usize,
    pcm: HeapCons<f32>,
    stamps: HeapCons<Anchor>,
    stats: Arc<super::CaptureStats>,
}

fn split<T>(source: Capture<T>) -> (T, Receiver) {
    (
        source.stream,
        Receiver {
            rate: source.rate,
            channels: source.channels.into(),
            pcm: source.consumer,
            stamps: source.stamps,
            stats: source.stats,
        },
    )
}

struct Lane {
    pending: VecDeque<[f32; 2]>,
    anchors: VecDeque<Anchor>,
    last: Option<Anchor>,
    rate: u32,
    sinc: SincResampler,
    base: u64,
    total: u64,
    peak: f32,
    mono: bool,
    sealed: bool,
}

impl Lane {
    fn new(receiver: &Receiver, mono: bool) -> Result<Self> {
        if !matches!(receiver.channels, 1 | 2) || receiver.rate > 96_000 {
            return Err("双路采集支持单声道或立体声，输入采样率最高 96 kHz".into());
        }
        Ok(Self {
            pending: VecDeque::new(),
            anchors: VecDeque::new(),
            last: None,
            rate: receiver.rate,
            sinc: SincResampler::new(f64::from(receiver.rate), MIX_RATE),
            base: 0,
            total: 0,
            peak: 0.0,
            mono,
            sealed: false,
        })
    }

    fn fetch(&mut self, source: &mut Receiver, samples: &mut [f32]) -> Result<()> {
        if source.stats.bad_buffer.load(Relaxed)
            || source.stats.dropped.load(Relaxed) != 0
            || source.stats.stamp_gap.load(Relaxed)
        {
            return Err("双路音源中断、丢帧或缺少时间戳".into());
        }
        while let Some(anchor) = source.stamps.try_pop() {
            if let Some(previous) = self.last {
                if anchor.host_ns <= previous.host_ns || anchor.frame <= previous.frame {
                    return Err("音源时间戳不连续".into());
                }
                let predicted = (anchor.frame - previous.frame) as f64 * 1e9 / f64::from(self.rate);
                let observed = (anchor.host_ns - previous.host_ns) as f64;
                if (observed - predicted).abs() > 2_000_000.0 + predicted * 0.003 {
                    return Err("音源时钟发生跳变".into());
                }
            } else if anchor.frame != 0 {
                return Err("音源缺少起始时间戳".into());
            }
            self.last = Some(anchor);
            self.anchors.push_back(anchor);
        }
        let count = source.pcm.pop_slice(samples);
        for frame in samples[..count].chunks_exact(source.channels) {
            if frame.iter().any(|sample| !sample.is_finite()) {
                return Err("音源返回了无效的 PCM 样本".into());
            }
            let left = frame[0].clamp(-1.0, 1.0);
            let right = frame.get(1).copied().unwrap_or(frame[0]).clamp(-1.0, 1.0);
            self.peak = self.peak.max(left.abs()).max(right.abs());
            let voice = (left + right) * 0.5;
            self.pending
                .push_back(if self.mono { [voice; 2] } else { [left, right] });
            self.total += 1;
        }
        if self.pending.len() > self.rate as usize * 3 {
            return Err("某一路音源停止供给，无法继续同步".into());
        }
        Ok(())
    }

    fn seal(&mut self) {
        self.sealed = true;
        while self
            .anchors
            .back()
            .is_some_and(|anchor| anchor.frame >= self.total)
        {
            self.anchors.pop_back();
        }
        if let Some(last) = self.anchors.back().copied()
            && last.frame < self.total - 1
        {
            let tail = self.total - 1 - last.frame;
            let host_ns = last.host_ns + (tail as f64 * 1e9 / f64::from(self.rate)).round() as u64;
            self.anchors.push_back(Anchor {
                frame: self.total - 1,
                host_ns,
            });
        }
    }

    fn at(&mut self, host: u64) -> Option<[f32; 2]> {
        loop {
            let first = *self.anchors.front()?;
            let next = self
                .anchors
                .iter()
                .enumerate()
                .skip(1)
                .take_while(|(_, point)| point.frame < self.total)
                .find(|(_, point)| point.host_ns - first.host_ns >= 120_000_000)
                .or_else(|| {
                    self.sealed
                        .then(|| (self.anchors.len() - 1, self.anchors.back().unwrap()))
                        .filter(|(index, _)| *index > 0)
                });
            let (index, last) = next?;
            let last = *last;
            if host > last.host_ns {
                self.anchors.drain(..index);
                continue;
            }
            if host < first.host_ns {
                return None;
            }
            let ratio = (host - first.host_ns) as f64 / (last.host_ns - first.host_ns) as f64;
            let frame = first.frame as f64 + ratio * (last.frame - first.frame) as f64;
            let middle = frame.floor() as u64;
            if !self.sealed && middle + RESAMPLE_RADIUS as u64 >= self.total {
                return None;
            }
            let min_keep = middle.saturating_sub(RESAMPLE_RADIUS as u64);
            while self.base < min_keep && self.pending.len() > RESAMPLE_RADIUS {
                self.pending.pop_front();
                self.base += 1;
            }
            return Some(self.sinc.at(frame, |index| {
                let index = index.clamp(self.base as isize, self.total as isize - 1);
                self.pending[(index as u64 - self.base) as usize]
            }));
        }
    }
}

struct Mixer {
    mac: Lane,
    mic: Lane,
    start: Option<u64>,
    frames: u64,
}

impl Mixer {
    fn render(&mut self, output: &mut Caf) -> Result<()> {
        if self.start.is_none() {
            self.start = self
                .mac
                .anchors
                .front()
                .zip(self.mic.anchors.front())
                .map(|(a, b)| a.host_ns.max(b.host_ns));
        }
        let Some(start) = self.start else {
            return Ok(());
        };
        let mut chunk = [0.0; 2048];
        let mut used = 0;
        loop {
            let host =
                start + (u128::from(self.frames) * 1_000_000_000 / u128::from(MIX_RATE)) as u64;
            let (Some(mac), Some(mic)) = (self.mac.at(host), self.mic.at(host)) else {
                break;
            };
            chunk[used] = ((mac[0] + mic[0]) * 0.5).clamp(-1.0, 1.0);
            chunk[used + 1] = ((mac[1] + mic[1]) * 0.5).clamp(-1.0, 1.0);
            self.frames += 1;
            used += 2;
            if used == chunk.len() {
                output.write(&chunk)?;
                used = 0;
            }
        }
        output.write(&chunk[..used])?;
        Ok(())
    }
}

fn capture_pair<T, U>(
    mac: Capture<T>,
    mic: Capture<U>,
    file: &NamedTempFile,
    control: &Control,
) -> Result<u64> {
    let mut output = Caf::new(file, MIX_RATE, 2)?;
    let (mac_stream, mut mac) = split(mac);
    let (mic_stream, mut mic) = split(mic);
    let mut mixer = Mixer {
        mac: Lane::new(&mac, false)?,
        mic: Lane::new(&mic, true)?,
        start: None,
        frames: 0,
    };
    let mut buffer = [0.0; 8192];
    let mut last_audio = Instant::now();
    let mut last_meter = last_audio;
    let result = (|| -> Result<()> {
        while !stopped(Some(control)) {
            mixer.mac.fetch(&mut mac, &mut buffer)?;
            mixer.mic.fetch(&mut mic, &mut buffer)?;
            let last_frames = mixer.frames;
            mixer.render(&mut output)?;
            if mixer.frames != last_frames {
                if last_frames == 0 {
                    notify(Some(control), Progress::Recording);
                }
                last_audio = Instant::now();
            } else if last_audio.elapsed() > NO_INPUT_TIMEOUT {
                return Err("等待两路音源同步超时".into());
            }
            if last_meter.elapsed() >= Duration::from_millis(100) {
                notify(
                    Some(control),
                    Progress::Meters {
                        mac: std::mem::take(&mut mixer.mac.peak),
                        mic: std::mem::take(&mut mixer.mic.peak),
                    },
                );
                last_meter = Instant::now();
            }
            thread::sleep(Duration::from_millis(4));
        }
        Ok(())
    })();
    drop(mac_stream);
    drop(mic_stream);
    if result.is_ok() {
        mixer.mac.fetch(&mut mac, &mut buffer)?;
        mixer.mic.fetch(&mut mic, &mut buffer)?;
        mixer.mac.seal();
        mixer.mic.seal();
        mixer.render(&mut output)?;
    }
    if output.samples != 0 {
        let duration = output.finish()?;
        result?;
        Ok(duration)
    } else {
        result?;
        Err("Recording was canceled before both audio sources arrived".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::queue;

    #[test]
    fn caf_spool_writes_past_sixty_seconds_with_a_valid_data_chunk() {
        let file = NamedTempFile::new().unwrap();
        let mut caf = Caf::new(&file, 48_000, 2).unwrap();
        let block = vec![0.125; 9600];
        for _ in 0..670 {
            caf.write(&block).unwrap();
        }
        assert_eq!(caf.finish().unwrap(), 67_000);
        let mut header = [0_u8; 68];
        std::io::Read::read_exact(&mut file.reopen().unwrap(), &mut header).unwrap();
        assert_eq!(&header[..4], b"caff");
        assert_eq!(&header[52..56], b"data");
        let chunk_size = i64::from_be_bytes(header[56..64].try_into().unwrap());
        assert_eq!(chunk_size, 67 * 48_000 * 2 * 4 + 4);
        assert_eq!(
            file.as_file().metadata().unwrap().len(),
            chunk_size as u64 + 64
        );
    }

    #[test]
    fn rolling_mixer_renders_continuously_and_releases_history() {
        let (mut a, a_receiver) = queue(48_000, 1).unwrap();
        let (mut b, b_receiver) = queue(48_000, 1).unwrap();
        let mut a_receive = Receiver {
            rate: 48_000,
            channels: 1,
            pcm: a_receiver.pcm,
            stamps: a_receiver.stamps,
            stats: Arc::clone(&a.stats),
        };
        let mut b_receive = Receiver {
            rate: 48_000,
            channels: 1,
            pcm: b_receiver.pcm,
            stamps: b_receiver.stamps,
            stats: Arc::clone(&b.stats),
        };
        let mut mixer = Mixer {
            mac: Lane::new(&a_receive, false).unwrap(),
            mic: Lane::new(&b_receive, true).unwrap(),
            start: None,
            frames: 0,
        };
        let file = NamedTempFile::new().unwrap();
        let mut caf = Caf::new(&file, MIX_RATE, 2).unwrap();
        let mut scratch = [0.0; 8192];
        for step in 0..240 {
            let host = 100_000_000 + step * 10_000_000;
            a.write(&[0.25; 480], host);
            b.write(&[-0.25; 480], host + 5_000_000);
            mixer.mac.fetch(&mut a_receive, &mut scratch).unwrap();
            mixer.mic.fetch(&mut b_receive, &mut scratch).unwrap();
            mixer.render(&mut caf).unwrap();
            assert!(mixer.mac.pending.len() < 12_000 && mixer.mic.pending.len() < 12_000);
        }
        assert!(mixer.frames > 108_000);
        mixer.mac.seal();
        mixer.mic.seal();
        mixer.render(&mut caf).unwrap();
        assert_eq!(mixer.frames, 114_960);
        assert_eq!(caf.finish().unwrap(), 2395);
    }
}
