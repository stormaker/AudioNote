use std::f64::consts::PI;

#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub frame: u64,
    pub host_ns: u64,
}

#[derive(Debug)]
pub struct ClockFit {
    reference_ns: u64,
    origin_offset_ns: f64,
    ns_per_frame: f64,
}

impl ClockFit {
    pub fn fit(anchors: &[Anchor], nominal_rate: u32) -> Result<Self, &'static str> {
        if nominal_rate == 0
            || anchors.len() < 3
            || anchors[0].frame != 0
            || anchors[0].host_ns == 0
            || anchors
                .windows(2)
                .any(|pair| pair[1].frame <= pair[0].frame || pair[1].host_ns <= pair[0].host_ns)
        {
            return Err("Capture timestamps are missing or nonmonotonic");
        }
        let first = anchors[0].host_ns;
        let last = anchors.last().unwrap().host_ns;
        if last - first < 100_000_000 {
            return Err("Insufficient time to estimate source clock");
        }
        let points = || {
            anchors
                .iter()
                .map(|stamp| (stamp.frame as f64, (stamp.host_ns - first) as f64))
        };
        let count = anchors.len() as f64;
        let (sum_x, sum_y) = points().fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x, sy + y));
        let (mean_x, mean_y) = (sum_x / count, sum_y / count);
        let (covariance, variance) = points().fold((0.0, 0.0), |(cross, square), (x, y)| {
            (
                cross + (x - mean_x) * (y - mean_y),
                square + (x - mean_x).powi(2),
            )
        });
        let ns_per_frame = covariance / variance;
        if (ns_per_frame / (1e9 / f64::from(nominal_rate)) - 1.0).abs() > 0.003 {
            return Err("The captured clock deviates from its nominal rate");
        }
        let origin_offset_ns = mean_y - ns_per_frame * mean_x;
        if points().any(|(x, y)| (y - (origin_offset_ns + ns_per_frame * x)).abs() > 2_000_000.0) {
            return Err("Capture timestamps contain a discontinuity");
        }
        Ok(Self {
            reference_ns: first,
            origin_offset_ns,
            ns_per_frame,
        })
    }

    pub fn frame_at(&self, host_ns: u64) -> f64 {
        ((i128::from(host_ns) - i128::from(self.reference_ns)) as f64 - self.origin_offset_ns)
            / self.ns_per_frame
    }

    pub fn effective_rate(&self) -> f64 {
        1e9 / self.ns_per_frame
    }

    fn first_host_ns(&self) -> u64 {
        self.reference_ns
            .saturating_add_signed(self.origin_offset_ns.ceil() as i64)
    }
}

pub struct TimedPcm {
    samples: Vec<f32>,
    channels: usize,
    clock: ClockFit,
}

impl TimedPcm {
    pub fn new(
        samples: Vec<f32>,
        channels: u16,
        rate: u32,
        anchors: &[Anchor],
    ) -> Result<Self, &'static str> {
        let channels = usize::from(channels);
        if !matches!(channels, 1 | 2)
            || samples.is_empty()
            || !samples.len().is_multiple_of(channels)
            || samples.iter().any(|value| !value.is_finite())
            || anchors
                .last()
                .is_some_and(|anchor| anchor.frame >= (samples.len() / channels) as u64)
        {
            return Err("Invalid PCM samples or timestamps for mixing");
        }
        Ok(Self {
            samples,
            channels,
            clock: ClockFit::fit(anchors, rate)?,
        })
    }

    pub fn rate(&self) -> f64 {
        self.clock.effective_rate()
    }

    fn frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    fn stereo_sample(&self, index: usize) -> [f32; 2] {
        let left = self.samples[index * self.channels];
        let right = if self.channels == 2 {
            self.samples[index * self.channels + 1]
        } else {
            left
        };
        [left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0)]
    }
}

pub const RESAMPLE_RADIUS: usize = 12;
const TAPS: usize = RESAMPLE_RADIUS * 2;
const PHASES: usize = 256;

fn kernel(input_rate: f64, output_rate: u32) -> Vec<[f32; TAPS]> {
    // Windowed sinc and a small margin below Nyquist when downsampling.
    let ratio = f64::from(output_rate) / input_rate;
    let cutoff = if ratio < 0.99 { ratio * 0.92 } else { 1.0 };
    (0..=PHASES)
        .map(|phase| {
            let mut weights = [0.0; TAPS];
            let fraction = phase as f64 / PHASES as f64;
            let half = (TAPS / 2) as f64;
            for (i, weight) in weights.iter_mut().enumerate() {
                let distance = i as f64 - (half - 1.0) - fraction;
                let angle = PI * cutoff * distance;
                let sinc = if angle.abs() < 1e-10 {
                    1.0
                } else {
                    angle.sin() / angle
                };
                let window = (0.5 + 0.5 * (PI * distance / half).cos()).max(0.0);
                *weight = (sinc * window * cutoff) as f32;
            }
            let sum: f32 = weights.iter().sum();
            weights.map(|value| value / sum)
        })
        .collect()
}

pub struct SincResampler(Vec<[f32; TAPS]>);

impl SincResampler {
    pub fn new(input_rate: f64, output_rate: u32) -> Self {
        Self(kernel(input_rate, output_rate))
    }

    pub fn at(&self, position: f64, frame_at: impl Fn(isize) -> [f32; 2]) -> [f32; 2] {
        let index = position.floor() as isize;
        let phase = ((position - position.floor()) * PHASES as f64).round() as usize;
        let mut stereo = [0.0, 0.0];
        for (tap, &weight) in self.0[phase].iter().enumerate() {
            let [left, right] = frame_at(index + tap as isize - (RESAMPLE_RADIUS - 1) as isize);
            stereo[0] += left * weight;
            stereo[1] += right * weight;
        }
        stereo
    }
}

fn overlap(app: &TimedPcm, mic: &TimedPcm, rate: u32) -> ([f64; 2], [f64; 2]) {
    let start = app.clock.first_host_ns().max(mic.clock.first_host_ns());
    let output_frame_ns = 1e9 / f64::from(rate);
    let starts = [app.clock.frame_at(start), mic.clock.frame_at(start)];
    let steps = [
        output_frame_ns / app.clock.ns_per_frame,
        output_frame_ns / mic.clock.ns_per_frame,
    ];
    (starts, steps)
}

pub fn available_mix_frames(app: &TimedPcm, mic: &TimedPcm, rate: u32) -> u64 {
    if rate == 0 {
        return 0;
    }
    let (starts, steps) = overlap(app, mic, rate);
    let remaining =
        |track: &TimedPcm, i: usize| ((track.frames() - 1) as f64 + 1e-6 - starts[i]) / steps[i];
    (remaining(app, 0).min(remaining(mic, 1)).floor() + 1.0).max(0.0) as u64
}

pub fn prepare_mix<'a>(
    app: &'a TimedPcm,
    mic: &'a TimedPcm,
    rate: u32,
    frames: u64,
) -> Result<impl Iterator<Item = [f32; 2]> + 'a, &'static str> {
    if rate == 0 || frames == 0 {
        return Err("Invalid output format for mixing");
    }
    let (starts, steps) = overlap(app, mic, rate);
    for (i, track) in [app, mic].into_iter().enumerate() {
        if starts[i] < -1e-6
            || starts[i] + (frames - 1) as f64 * steps[i] > (track.frames() - 1) as f64 + 1e-6
        {
            return Err("The two sources did not overlap for the requested duration");
        }
    }
    let app_kernel = SincResampler::new(app.rate(), rate);
    let mic_kernel = SincResampler::new(mic.rate(), rate);
    Ok((0..frames).map(move |index| {
        let [app_l, app_r] = app_kernel.at(starts[0] + index as f64 * steps[0], |frame| {
            app.stereo_sample(frame.clamp(0, app.frames() as isize - 1) as usize)
        });
        let [mic_l, mic_r] = mic_kernel.at(starts[1] + index as f64 * steps[1], |frame| {
            mic.stereo_sample(frame.clamp(0, mic.frames() as isize - 1) as usize)
        });
        let voice = (mic_l + mic_r) * 0.5;
        [
            (app_l * 0.5 + voice * 0.5).clamp(-1.0, 1.0),
            (app_r * 0.5 + voice * 0.5).clamp(-1.0, 1.0),
        ]
    }))
}
