//! JSONL script playback for the XR emulator (x0122).
//!
//! Guarantees: same script + fixed `EMU_FRAME_DT` → identical `XrInputSample`
//! series (virtual clock, not wall clock).
//! Non-guarantees: E2E determinism across network / host physics; live socket
//! control (→ P3).

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use glam::{Vec2, Vec3};
use serde::Deserialize;
use serde_json::Value;

use super::backend::EMU_FRAME_DT;
use super::input::EmuInputState;

const ENV_SCRIPT: &str = "ALCHEMY_XR_EMU_SCRIPT";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptHand {
    Left,
    Right,
}

impl ScriptHand {
    fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }

    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "left" | "l" => Ok(Self::Left),
            "right" | "r" => Ok(Self::Right),
            other => bail!("unknown hand {other:?} (expected left|right)"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScriptButton {
    Menu,
    Select,
    ContextLeft,
    ContextRight,
}

impl ScriptButton {
    fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "menu" => Ok(Self::Menu),
            "select" => Ok(Self::Select),
            "context_left" | "context-left" | "y" => Ok(Self::ContextLeft),
            "context_right" | "context-right" | "b" => Ok(Self::ContextRight),
            other => {
                bail!("unknown press/release {other:?} (menu|select|context_left|context_right)")
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ScriptAction {
    Head {
        pos: Option<Vec3>,
        yaw_deg: Option<f32>,
        pitch_deg: Option<f32>,
    },
    Press(ScriptButton),
    Release(ScriptButton),
    Aim {
        hand: ScriptHand,
        yaw_deg: Option<f32>,
        pitch_deg: Option<f32>,
    },
    Trigger {
        hand: ScriptHand,
        value: f32,
    },
    Grab {
        hand: ScriptHand,
        value: f32,
    },
    Stick {
        hand: ScriptHand,
        value: Vec2,
    },
    Capture(String),
    Presence(bool),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ScriptEvent {
    pub t_ms: u64,
    pub action: ScriptAction,
}

/// One frame of side-effects after advancing the virtual clock.
#[derive(Clone, Debug, Default)]
pub struct ScriptFrameEffects {
    pub captures: Vec<String>,
    pub presence: Option<bool>,
    /// Virtual time (ms) at which events on this tick were applied (before dt advance).
    pub at_ms: f64,
}

/// Fixed-dt JSONL player. Does not sleep; caller advances with `EMU_FRAME_DT`.
#[derive(Debug)]
pub struct ScriptPlayer {
    events: Vec<ScriptEvent>,
    next_idx: usize,
    /// Virtual time in milliseconds (advances by fixed dt each frame).
    virtual_ms: f64,
    has_presence_events: bool,
}

impl ScriptPlayer {
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(raw) = std::env::var(ENV_SCRIPT) else {
            return Ok(None);
        };
        let path = PathBuf::from(raw.trim());
        if path.as_os_str().is_empty() {
            return Ok(None);
        }
        Ok(Some(Self::load(&path)?))
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path)
            .with_context(|| format!("read {ENV_SCRIPT}={}", path.display()))?;
        let events = parse_jsonl(&text).with_context(|| format!("parse {}", path.display()))?;
        let has_presence_events = events
            .iter()
            .any(|e| matches!(e.action, ScriptAction::Presence(_)));
        log::info!(
            "xr-emu: loaded script {} ({} events, presence={has_presence_events}, dt={EMU_FRAME_DT})",
            path.display(),
            events.len()
        );
        Ok(Self {
            events,
            next_idx: 0,
            virtual_ms: 0.0,
            has_presence_events,
        })
    }

    pub fn has_presence_events(&self) -> bool {
        self.has_presence_events
    }

    pub fn virtual_ms(&self) -> f64 {
        self.virtual_ms
    }

    pub fn finished(&self) -> bool {
        self.next_idx >= self.events.len()
    }

    /// Advance virtual time by `dt`, then apply all events with `t_ms <=` new time.
    ///
    /// Events that fall between frame boundaries are applied on the frame that
    /// crosses their `t_ms` (no skips under fixed dt).
    pub fn tick(&mut self, state: &mut EmuInputState, dt: f32) -> ScriptFrameEffects {
        let frame_start_ms = self.virtual_ms;
        self.virtual_ms += f64::from(dt) * 1000.0;
        let mut effects = ScriptFrameEffects {
            at_ms: frame_start_ms,
            ..ScriptFrameEffects::default()
        };
        while self.next_idx < self.events.len() {
            let ev = &self.events[self.next_idx];
            if (ev.t_ms as f64) > self.virtual_ms + f64::EPSILON {
                break;
            }
            // Prefer the scripted timestamp for presence hysteresis.
            if matches!(ev.action, ScriptAction::Presence(_)) {
                effects.at_ms = ev.t_ms as f64;
            }
            apply_action(state, &ev.action, &mut effects);
            self.next_idx += 1;
        }
        effects
    }
}

fn apply_action(
    state: &mut EmuInputState,
    action: &ScriptAction,
    effects: &mut ScriptFrameEffects,
) {
    match action {
        ScriptAction::Head {
            pos,
            yaw_deg,
            pitch_deg,
        } => {
            if let Some(p) = pos {
                state.head_pos = *p;
            }
            if let Some(yaw) = yaw_deg {
                state.head_yaw = yaw.to_radians();
            }
            if let Some(pitch) = pitch_deg {
                state.head_pitch = pitch.to_radians();
            }
        }
        ScriptAction::Press(btn) => set_button(state, *btn, true),
        ScriptAction::Release(btn) => set_button(state, *btn, false),
        ScriptAction::Aim {
            hand,
            yaw_deg,
            pitch_deg,
        } => {
            let i = hand.index();
            if let Some(yaw) = yaw_deg {
                state.hand_yaw[i] = yaw.to_radians();
            }
            if let Some(pitch) = pitch_deg {
                state.hand_pitch[i] = pitch.to_radians();
            }
        }
        ScriptAction::Trigger { hand, value } => {
            state.set_trigger(hand.index(), value.clamp(0.0, 1.0));
        }
        ScriptAction::Grab { hand, value } => {
            state.set_grab(hand.index(), value.clamp(0.0, 1.0));
        }
        ScriptAction::Stick { hand, value } => {
            let mut sticks = state.script_stick.unwrap_or([Vec2::ZERO, Vec2::ZERO]);
            sticks[hand.index()] = *value;
            state.script_stick = Some(sticks);
        }
        ScriptAction::Capture(tag) => effects.captures.push(tag.clone()),
        ScriptAction::Presence(present) => effects.presence = Some(*present),
    }
}

fn set_button(state: &mut EmuInputState, btn: ScriptButton, pressed: bool) {
    match btn {
        ScriptButton::Menu => state.menu = pressed,
        ScriptButton::Select => state.select = pressed,
        ScriptButton::ContextLeft => state.context[0] = pressed,
        ScriptButton::ContextRight => state.context[1] = pressed,
    }
}

fn parse_jsonl(text: &str) -> Result<Vec<ScriptEvent>> {
    let mut events = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let value: Value = serde_json::from_str(line)
            .with_context(|| format!("line {}: invalid JSON", line_no + 1))?;
        let obj = value
            .as_object()
            .with_context(|| format!("line {}: expected JSON object", line_no + 1))?;
        let t_ms = obj
            .get("t_ms")
            .and_then(|v| v.as_u64())
            .with_context(|| format!("line {}: missing t_ms", line_no + 1))?;

        let mut line_actions = Vec::new();
        for (key, val) in obj {
            if key == "t_ms" {
                continue;
            }
            line_actions.push(
                parse_action(key, val)
                    .with_context(|| format!("line {}: key {key}", line_no + 1))?,
            );
        }
        if line_actions.is_empty() {
            bail!("line {}: no actions (only t_ms)", line_no + 1);
        }
        // Stable order within a line for determinism when multiple keys appear.
        line_actions.sort_by_key(action_rank);
        for action in line_actions {
            events.push(ScriptEvent { t_ms, action });
        }
    }
    events.sort_by(|a, b| {
        a.t_ms
            .cmp(&b.t_ms)
            .then(action_rank(&a.action).cmp(&action_rank(&b.action)))
    });
    Ok(events)
}

fn action_rank(action: &ScriptAction) -> u8 {
    match action {
        ScriptAction::Head { .. } => 0,
        ScriptAction::Aim { .. } => 1,
        ScriptAction::Stick { .. } => 2,
        ScriptAction::Trigger { .. } => 3,
        ScriptAction::Grab { .. } => 4,
        ScriptAction::Press(_) => 5,
        ScriptAction::Release(_) => 6,
        ScriptAction::Presence(_) => 7,
        ScriptAction::Capture(_) => 8,
    }
}

fn parse_action(key: &str, val: &Value) -> Result<ScriptAction> {
    match key {
        "head" => {
            let h: HeadJson = serde_json::from_value(val.clone())?;
            Ok(ScriptAction::Head {
                pos: h.pos.map(|p| Vec3::new(p[0], p[1], p[2])),
                yaw_deg: h.yaw_deg,
                pitch_deg: h.pitch_deg,
            })
        }
        "press" => {
            let name = val.as_str().with_context(|| "press expects string")?;
            Ok(ScriptAction::Press(ScriptButton::parse(name)?))
        }
        "release" => {
            let name = val.as_str().with_context(|| "release expects string")?;
            Ok(ScriptAction::Release(ScriptButton::parse(name)?))
        }
        "aim" => {
            let a: AimJson = serde_json::from_value(val.clone())?;
            Ok(ScriptAction::Aim {
                hand: ScriptHand::parse(&a.hand)?,
                yaw_deg: a.yaw_deg,
                pitch_deg: a.pitch_deg,
            })
        }
        "trigger" => {
            let t: HandValueJson = serde_json::from_value(val.clone())?;
            Ok(ScriptAction::Trigger {
                hand: ScriptHand::parse(&t.hand)?,
                value: t.value,
            })
        }
        "grab" | "squeeze" => {
            let t: HandValueJson = serde_json::from_value(val.clone())?;
            Ok(ScriptAction::Grab {
                hand: ScriptHand::parse(&t.hand)?,
                value: t.value,
            })
        }
        "stick" => {
            let s: StickJson = serde_json::from_value(val.clone())?;
            let value = match s.value {
                Some(v) => Vec2::new(v[0], v[1]),
                None => Vec2::new(s.x.unwrap_or(0.0), s.y.unwrap_or(0.0)),
            };
            Ok(ScriptAction::Stick {
                hand: ScriptHand::parse(&s.hand)?,
                value,
            })
        }
        "capture" => {
            let tag = val
                .as_str()
                .with_context(|| "capture expects string tag")?
                .to_string();
            if tag.is_empty() {
                bail!("capture tag must be non-empty");
            }
            Ok(ScriptAction::Capture(tag))
        }
        "presence" => {
            let present = val.as_bool().with_context(|| "presence expects bool")?;
            Ok(ScriptAction::Presence(present))
        }
        other => bail!("unknown action key {other:?}"),
    }
}

#[derive(Deserialize)]
struct HeadJson {
    pos: Option<[f32; 3]>,
    yaw_deg: Option<f32>,
    pitch_deg: Option<f32>,
}

#[derive(Deserialize)]
struct AimJson {
    hand: String,
    yaw_deg: Option<f32>,
    pitch_deg: Option<f32>,
}

#[derive(Deserialize)]
struct HandValueJson {
    hand: String,
    value: f32,
}

#[derive(Deserialize)]
struct StickJson {
    hand: String,
    x: Option<f32>,
    y: Option<f32>,
    value: Option<[f32; 2]>,
}

#[cfg(test)]
mod tests {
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
}
