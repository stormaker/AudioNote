use audionote::mix::{Anchor, ClockFit, TimedPcm, prepare_mix};

fn anchors(rate: f64, origin: u64, nominal: u32, duration: u64) -> Vec<Anchor> {
    (0..duration * 4)
        .map(|i| {
            let frame = i * u64::from(nominal) / 4;
            Anchor {
                frame,
                host_ns: origin + (frame as f64 * 1e9 / rate).round() as u64,
            }
        })
        .collect()
}

#[test]
fn clock_model_corrects_relative_drift_across_thirty_minutes() {
    let origin = 240_000_000_000;
    let one = ClockFit::fit(&anchors(48_004.8, origin, 48_000, 1801), 48_000).unwrap();
    let two = ClockFit::fit(
        &anchors(44_095.59, origin + 37_000_000, 44_100, 1801),
        44_100,
    )
    .unwrap();
    let event = origin + 1_800_000_000_000;
    let a = one.frame_at(event);
    let b = two.frame_at(event);
    assert!((a - 48_004.8 * 1800.0).abs() < 0.01);
    assert!((b - 44_095.59 * (1800.0 - 0.037)).abs() < 0.01);
    assert!((a - 48_000.0 * 1800.0).abs() > 8000.0); // Ignoring drift fails.
}

#[test]
fn dual_source_mix_aligns_a_marker_and_centers_the_microphone() {
    let origin = 240_000_000_000;
    let mut app = vec![0.0; 96_000 * 2];
    let mut mic = vec![0.0; 88_200];
    app[48_000 * 2] = 1.0;
    mic[43_659] = 1.0; // The microphone starts 10 ms later.
    let app = TimedPcm::new(app, 2, 48_000, &anchors(48_000.0, origin, 48_000, 2)).unwrap();
    let mic = TimedPcm::new(
        mic,
        1,
        44_100,
        &anchors(44_100.0, origin + 10_000_000, 44_100, 2),
    )
    .unwrap();
    let result: Vec<_> = prepare_mix(&app, &mic, 48_000, 48_000).unwrap().collect();
    assert_eq!(result.len(), 48_000);
    let peak = result
        .iter()
        .enumerate()
        .max_by(|a, b| a.1[0].total_cmp(&b.1[0]))
        .unwrap();
    assert_eq!(peak.0, 47_520);
    assert!(peak.1[0] > 0.8 && peak.1[1] > 0.39);
    assert!(result.iter().flatten().all(|sample| sample.abs() <= 1.0));
}

#[test]
fn incomplete_or_discontinuous_clocks_do_not_publish_a_false_mix() {
    let mut stamps = anchors(48_000.0, 240_000_000_000, 48_000, 2);
    stamps[3].host_ns += 20_000_000;
    assert!(ClockFit::fit(&stamps, 48_000).is_err());
    assert!(ClockFit::fit(&stamps[..2], 48_000).is_err());
    let stamps = anchors(48_000.0, 240_000_000_000, 48_000, 1);
    let app = TimedPcm::new(vec![0.0; 48_000 * 2], 2, 48_000, &stamps).unwrap();
    let mic = TimedPcm::new(vec![0.0; 48_000], 1, 48_000, &stamps).unwrap();
    assert!(prepare_mix(&app, &mic, 48_000, 48_001).is_err());
}

#[test]
fn downsampling_attenuates_frequencies_above_the_output_nyquist_limit() {
    let rate = 96_000;
    let origin = 240_000_000_000;
    let app: Vec<_> = (0..rate * 2)
        .map(|i| {
            let angle = f64::from(i) * std::f64::consts::TAU / f64::from(rate);
            (0.3 * (angle * 5000.0).sin() + 0.3 * (angle * 30_000.0).sin()) as f32
        })
        .collect();
    let app = TimedPcm::new(app, 1, rate, &anchors(f64::from(rate), origin, rate, 2)).unwrap();
    let mic = TimedPcm::new(
        vec![0.0; 96_000],
        1,
        48_000,
        &anchors(48_000.0, origin, 48_000, 2),
    )
    .unwrap();
    let frames: Vec<_> = prepare_mix(&app, &mic, 48_000, 72_000).unwrap().collect();
    let measure = |hz: f64| {
        let (cos, sin) = frames[12_000..60_000].iter().enumerate().fold(
            (0.0, 0.0),
            |(cos, sin), (i, sample)| {
                let angle = (i as f64 * hz * std::f64::consts::TAU) / 48_000.0;
                let value = f64::from(sample[0]);
                (cos + angle.cos() * value, sin + angle.sin() * value)
            },
        );
        (cos.hypot(sin) * 2.0) / 48_000.0
    };
    assert!(measure(5000.0) > 0.14);
    assert!(measure(18_000.0) < 0.001);
}
