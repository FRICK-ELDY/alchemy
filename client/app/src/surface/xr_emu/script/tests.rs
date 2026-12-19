use super::*;
use crate::surface::xr::sample::XrInputSample;

const SAMPLE_SCRIPT: &str = r#"
{"t_ms":0,"head":{"pos":[0,1.6,0],"yaw_deg":0,"pitch_deg":0}}
{"t_ms":500,"press":"menu"}
{"t_ms":600,"release":"menu"}
{"t_ms":800,"aim":{"hand":"right","yaw_deg":5,"pitch_deg":-10}}
{"t_ms":1000,"trigger":{"hand":"right","value":1.0}}
{"t_ms":1100,"trigger":{"hand":"right","value":0.0}}
{"t_ms":1500,"capture":"dash_open"}
{"t_ms":1600,"presence":false}
"#;

fn fingerprint(sample: &XrInputSample) -> String {
    format!(
        "h={:?};menu={};tr={:?};aimR={:?};stick={:?}",
        sample.head.0,
        sample.menu,
        sample.trigger,
        sample.aim[1].map(|(p, _)| (p.x, p.y, p.z)),
        sample.stick
    )
}

fn series_from(script: &str, frames: usize) -> (Vec<String>, Vec<String>, Vec<Option<bool>>) {
    let events = parse_jsonl(script).expect("parse");
    let mut player = ScriptPlayer {
        events,
        next_idx: 0,
        virtual_ms: 0.0,
        has_presence_events: true,
    };
    let mut state = EmuInputState::default();
    let mut fps = Vec::new();
    let mut captures = Vec::new();
    let mut presence = Vec::new();
    for _ in 0..frames {
        let effects = player.tick(&mut state, EMU_FRAME_DT);
        captures.extend(effects.captures);
        presence.push(effects.presence);
        let mut sample = XrInputSample::default();
        state.fill_sample(&mut sample, true);
        fps.push(fingerprint(&sample));
    }
    (fps, captures, presence)
}

#[test]
fn same_script_same_dt_is_deterministic() {
    let frames = 130; // ~1.8s at 72 Hz covers capture @1500ms
    let (a, caps_a, pres_a) = series_from(SAMPLE_SCRIPT, frames);
    let (b, caps_b, pres_b) = series_from(SAMPLE_SCRIPT, frames);
    assert_eq!(a, b);
    assert_eq!(caps_a, vec!["dash_open".to_string()]);
    assert_eq!(caps_b, caps_a);
    assert_eq!(pres_a, pres_b);
    assert!(pres_a.iter().any(|p| *p == Some(false)));
}

#[test]
fn menu_press_release_edges() {
    let events = parse_jsonl(
        r#"
{"t_ms":0,"press":"menu"}
{"t_ms":20,"release":"menu"}
"#,
    )
    .unwrap();
    let mut player = ScriptPlayer {
        events,
        next_idx: 0,
        virtual_ms: 0.0,
        has_presence_events: false,
    };
    let mut state = EmuInputState::default();
    let e0 = player.tick(&mut state, EMU_FRAME_DT);
    assert!(e0.captures.is_empty());
    assert!(state.menu);
    // Advance past 20ms (event applied on the frame that crosses t_ms).
    while player.virtual_ms() < 25.0 {
        let _ = player.tick(&mut state, EMU_FRAME_DT);
    }
    assert!(!state.menu);
}

#[test]
fn parse_rejects_unknown_key() {
    let err = parse_jsonl(r#"{"t_ms":0,"nope":1}"#).unwrap_err();
    assert!(format!("{err:#}").contains("unknown action"));
}

#[test]
fn synthetic_presence_drives_hotswitch_auto() {
    use crate::surface::hotswitch::{HotswitchConfig, HotswitchController, PresentationGate};
    use std::time::{Duration, Instant};

    let script = r#"
{"t_ms":0,"presence":true}
{"t_ms":100,"presence":false}
"#;
    let events = parse_jsonl(script).unwrap();
    let mut player = ScriptPlayer {
        events,
        next_idx: 0,
        virtual_ms: 0.0,
        has_presence_events: true,
    };
    let mut state = EmuInputState::default();
    let gate = PresentationGate::default();
    gate.set_hotswitch_auto(true);
    let cfg = HotswitchConfig {
        hysteresis: Duration::from_millis(50),
        ..HotswitchConfig::default()
    };
    let mut ctrl = HotswitchController::new(true, cfg);
    let origin = Instant::now();

    // Seed like the session loop (HMD on) so grace won't suppress.
    ctrl.on_presence(true, origin);
    while player.virtual_ms() < 200.0 {
        let effects = player.tick(&mut state, EMU_FRAME_DT);
        if let Some(present) = effects.presence {
            let at = Duration::from_secs_f64(effects.at_ms.max(0.0) / 1000.0);
            ctrl.on_presence(present, origin + at);
        }
        let now = origin + Duration::from_secs_f64(player.virtual_ms() / 1000.0);
        ctrl.tick(&gate, now);
    }
    assert!(
        !gate.vr_active(),
        "presence:false after hysteresis should auto-switch to Desktop"
    );
}
