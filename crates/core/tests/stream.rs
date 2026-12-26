use onda_core::*;
use std::time::{Duration, Instant};
fn gaming() -> Settings {
    Preset::Gaming.settings()
}

#[test]
fn invalid_updates_leave_current_stream_usable() {
    let mut p = Onda::from_settings(gaming()).unwrap();
    let mut bad = gaming();
    bad.eq[2][2] = 0.;
    assert!(p.configure(bad).is_err());
    assert!(p.set_noise_suppression(f32::NAN).is_err());
    assert!(p.settings() == gaming());
    assert!(p.process(&mut [f32::NAN; FRAME_SIZE]).is_err());
    p.enable(Effect::NoiseSuppression, false);
    assert_eq!(p.settings().delay_ms(), 0);
    let mut frame = [0.1; FRAME_SIZE];
    p.process(&mut frame).unwrap();
    assert!(peak(&frame) > 0.);
}

#[test]
fn missing_weights_dont_break_eco() {
    let mut live = LiveProcessor::new(Onda::with_models(gaming(), "missing-dir").unwrap());
    let start = Instant::now();
    loop {
        let mut frame = [0.1; FRAME_SIZE];
        if live.process(Preset::Studio.settings(), &mut frame).is_err() {
            assert!(live.active().settings() == gaming());
            assert_eq!(live.process(gaming(), &mut frame).unwrap(), Update::Ready);
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(10));
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn latest_selection_wins() {
    let mut live = LiveProcessor::new(Onda::from_settings(gaming()).unwrap());
    let mut x = [0.01; FRAME_SIZE];
    assert_eq!(
        live.process(Preset::Studio.settings(), &mut x).unwrap(),
        Update::Loading
    );
    assert_eq!(live.process(gaming(), &mut x).unwrap(), Update::Ready);
    for target in [Preset::Natural, Preset::Studio, Preset::Gaming] {
        let mut s = target.settings();
        s.mix = 67.;
        let start = Instant::now();
        loop {
            let mut x = [0.01; FRAME_SIZE];
            let state = live.process(s, &mut x).unwrap();
            assert!(x.iter().all(|v| v.is_finite()));
            if state == Update::Switched {
                break;
            }
            assert_eq!(state, Update::Loading);
            assert!(start.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(live.active().settings() == s);
    }
}

#[test]
fn no_weights_required_until_enabled() {
    let mut s = Preset::Studio.settings();
    s.on[1] = false;
    let mut p = Onda::with_models(s, "missing-dir").unwrap();
    p.process(&mut [0.1; 480]).unwrap();
    assert!(p.configure(Preset::Studio.settings()).is_err());
    assert!(p.settings() == s);
    s.bypass = true;
    s.on[1] = true;
    p.configure(s).unwrap();
    let mut x = [0.1; 480];
    p.process(&mut x).unwrap();
    assert_eq!(x, [0.1; 480]);
}

#[test]
fn same_mode_reloads_in_background_after_bypass() {
    let mut s = gaming();
    let mut live = LiveProcessor::new(Onda::from_settings(s).unwrap());
    s.bypass = true;
    let mut x = [0.01; 480];
    assert_eq!(live.process(s, &mut x).unwrap(), Update::Ready);
    assert_eq!(x, [0.01; 480]);
    s.bypass = false;
    assert_eq!(live.process(s, &mut x).unwrap(), Update::Loading);
    let deadline = Instant::now() + Duration::from_secs(5);
    while live.process(s, &mut x).unwrap() != Update::Switched {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(live.active().settings() == s);
}

#[test]
fn disabling_noise_crossfades_into_dry_audio() {
    let mut s = Settings {
        mode: Mode::Eco,
        on: [false; 8],
        mix: 0.,
        ..Default::default()
    };
    s.on[1] = true;
    let mut live = LiveProcessor::new(Onda::from_settings(s).unwrap());
    live.process(s, &mut [0.25; 480]).unwrap();
    s.on[1] = false;
    let mut x = [-0.25; 480];
    live.process(s, &mut x).unwrap();
    assert!(x[0] > 0.24 && x[239].abs() < 0.001 && x[479] == -0.25);
}

#[test]
fn quiet_onset_stays_at_the_same_delay_after_standby() {
    let mut s = Settings {
        mode: Mode::Balanced,
        on: [false; 8],
        mix: 0.,
        ..Default::default()
    };
    s.on[1] = true;
    let mut live = LiveProcessor::new(Onda::from_settings(s).unwrap());
    for i in 0..100 {
        let mut x = [match i {
            80 => 0.0001,
            81 => 0.01,
            _ => 0.,
        }; 480];
        live.process(s, &mut x).unwrap();
        assert_eq!(
            x[0],
            match i {
                85 => 0.0001,
                86 => 0.01,
                _ => 0.,
            }
        );
    }
}
