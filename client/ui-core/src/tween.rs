//! SoA tween table — paint values only; host passes `now_ms` (foundation §6).

use crate::node::NodeKey;

/// Max concurrent tweens per panel (foundation §11).
pub const MAX_TWEENS_PER_PANEL: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TweenProp {
    ColorR,
    ColorG,
    ColorB,
    ColorA,
    TranslateX,
    TranslateY,
    Scale,
}

/// Arguments for [`TweenTable::push`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TweenSpec {
    pub key: NodeKey,
    pub prop: TweenProp,
    pub from: f32,
    pub to: f32,
    pub t0_ms: u64,
    pub dur_ms: u32,
    pub ease: Ease,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ease {
    Linear,
    /// cubic-bezier(0, 0, 0.2, 1) approximated.
    EaseOut,
    /// cubic-bezier(0.4, 0, 0.2, 1) approximated.
    EaseInOut,
}

impl Ease {
    pub fn sample(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => t,
            Self::EaseOut => 1.0 - (1.0 - t).powi(3),
            Self::EaseInOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
        }
    }
}

/// Structure-of-arrays tween storage.
#[derive(Clone, Debug, Default)]
pub struct TweenTable {
    pub key: Vec<NodeKey>,
    pub prop: Vec<TweenProp>,
    pub from: Vec<f32>,
    pub to: Vec<f32>,
    pub t0_ms: Vec<u64>,
    pub dur_ms: Vec<u32>,
    pub ease: Vec<Ease>,
}

impl TweenTable {
    pub fn clear(&mut self) {
        self.key.clear();
        self.prop.clear();
        self.from.clear();
        self.to.clear();
        self.t0_ms.clear();
        self.dur_ms.clear();
        self.ease.clear();
    }

    pub fn len(&self) -> usize {
        self.key.len()
    }

    pub fn is_empty(&self) -> bool {
        self.key.is_empty()
    }

    /// Push if under budget. Returns false when full.
    pub fn push(&mut self, spec: TweenSpec) -> bool {
        if self.len() >= MAX_TWEENS_PER_PANEL {
            return false;
        }
        self.key.push(spec.key);
        self.prop.push(spec.prop);
        self.from.push(spec.from);
        self.to.push(spec.to);
        self.t0_ms.push(spec.t0_ms);
        self.dur_ms.push(spec.dur_ms);
        self.ease.push(spec.ease);
        true
    }

    /// Sample active tweens; remove completed. Returns keys that need repaint.
    pub fn tick(&mut self, now_ms: u64, reduce_motion: bool) -> Vec<NodeKey> {
        let mut dirty = Vec::new();
        let mut i = 0;
        while i < self.len() {
            let dur = self.dur_ms[i] as u64;
            let done = reduce_motion || now_ms.saturating_sub(self.t0_ms[i]) >= dur;
            if done {
                dirty.push(self.key[i]);
                self.swap_remove(i);
                continue;
            }
            dirty.push(self.key[i]);
            i += 1;
        }
        dirty.sort_unstable();
        dirty.dedup();
        dirty
    }

    /// Current interpolated value for (key, prop), if any.
    pub fn sample(&self, key: NodeKey, prop: TweenProp, now_ms: u64) -> Option<f32> {
        for i in 0..self.len() {
            if self.key[i] == key && self.prop[i] == prop {
                let elapsed = now_ms.saturating_sub(self.t0_ms[i]) as f32;
                let dur = self.dur_ms[i].max(1) as f32;
                let t = self.ease[i].sample(elapsed / dur);
                return Some(self.from[i] + (self.to[i] - self.from[i]) * t);
            }
        }
        None
    }

    fn swap_remove(&mut self, i: usize) {
        self.key.swap_remove(i);
        self.prop.swap_remove(i);
        self.from.swap_remove(i);
        self.to.swap_remove(i);
        self.t0_ms.swap_remove(i);
        self.dur_ms.swap_remove(i);
        self.ease.swap_remove(i);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_empties_when_done() {
        let mut t = TweenTable::default();
        t.push(TweenSpec {
            key: NodeKey(1),
            prop: TweenProp::ColorA,
            from: 0.0,
            to: 1.0,
            t0_ms: 0,
            dur_ms: 100,
            ease: Ease::EaseOut,
        });
        assert!(!t.is_empty());
        let dirty = t.tick(100, false);
        assert_eq!(dirty, vec![NodeKey(1)]);
        assert!(t.is_empty());
    }
}
