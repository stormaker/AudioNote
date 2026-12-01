use super::{Capture, Result, Source, mic, pinned_mac_scope, tap};
use cpal::traits::StreamTrait;
use ringbuf::traits::Consumer;
use std::{
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    thread,
    time::{Duration, Instant},
};

const REPORT_INTERVAL: Duration = Duration::from_millis(100);
const POLL_INTERVAL: Duration = Duration::from_millis(10);

pub(crate) fn monitor(
    source: Source<'_>,
    expected_app_object: Option<u32>,
    stop: &AtomicBool,
    update: impl Fn(f32, f32),
) -> Result<()> {
    let (mac, mic_id) = match source {
        Source::System => (Some(None), None),
        Source::App(pid) => (Some(Some(pid)), None),
        Source::Mic(id) => (None, Some(id)),
        Source::Mix { pid, device } => (Some(pid), Some(device)),
    };
    if stop.load(Relaxed) {
        return Ok(());
    }

    let mut sound = mac
        .map(|pid| {
            if pid.is_some() && expected_app_object.is_none() {
                return Err("An application audio preview requires its selected source ID".into());
            }
            tap::open(pinned_mac_scope(pid, expected_app_object)?)
        })
        .transpose()?;
    if stop.load(Relaxed) {
        return Ok(());
    }

    let mut microphone = if let Some(id) = mic_id
        && mic::permission_state()? == "authorized"
    {
        let capture = mic::prepare_authorized(id)?;
        if stop.load(Relaxed) {
            return Ok(());
        }
        capture.stream.play()?;
        Some(capture)
    } else {
        None
    };
    if sound.is_none() && microphone.is_none() {
        return Ok(());
    }

    let mut buffer = [0.0; 8192];
    let mut levels = [0.0_f32; 2];
    let mut last_report = Instant::now();
    while !stop.load(Relaxed) {
        drain_lane(&mut sound, &mut buffer, &mut levels[0]);
        drain_lane(&mut microphone, &mut buffer, &mut levels[1]);
        if sound.is_none() && microphone.is_none() {
            return Err("The selected audio sources stopped responding".into());
        }
        if last_report.elapsed() >= REPORT_INTERVAL {
            update(levels[0], levels[1]);
            levels = [0.0; 2];
            last_report = Instant::now();
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

fn drain_lane<T>(capture: &mut Option<Capture<T>>, buffer: &mut [f32], level: &mut f32) {
    let Some(input) = capture else {
        return;
    };
    if input.stats.bad_buffer.load(Relaxed) {
        *capture = None;
        *level = 0.0;
        return;
    }
    // Metering only consumes the live peak. No samples or timestamps are retained.
    while input.stamps.try_pop().is_some() {}
    let count = input.consumer.pop_slice(buffer);
    *level = buffer[..count]
        .iter()
        .filter(|sample| sample.is_finite())
        .fold(*level, |peak, sample| peak.max(sample.abs().min(1.0)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::queue;
    use std::sync::Arc;

    #[test]
    fn canceled_preview_exits_before_validating_or_opening_a_source() {
        let stop = AtomicBool::new(true);
        monitor(Source::App(i32::MIN), None, &stop, |_, _| {
            panic!("A canceled preview must not publish a level")
        })
        .unwrap();
    }

    #[test]
    fn preview_drains_signal_and_releases_failed_inputs() {
        let (mut input, reader) = queue(48_000, 1).unwrap();
        let mut capture = Some(Capture {
            stream: (),
            consumer: reader.pcm,
            stamps: reader.stamps,
            stats: Arc::clone(&input.stats),
            rate: 48_000,
            channels: 1,
        });
        input.write(&[0.1, -0.75, f32::NAN], 1);
        let mut peak = 0.0;
        drain_lane(&mut capture, &mut [0.0; 16], &mut peak);
        assert_eq!(peak, 0.75);
        peak = 0.0;
        drain_lane(&mut capture, &mut [0.0; 16], &mut peak);
        assert_eq!(peak, 0.0);
        input.stats.bad_buffer.store(true, Relaxed);
        drain_lane(&mut capture, &mut [0.0; 16], &mut peak);
        assert!(capture.is_none());
    }
}
