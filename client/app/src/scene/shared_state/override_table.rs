//! Lock-free Ring 2 volatile visual override tables (`ConcurrentSlab`) (s-1094).
//!
//! # Guarantees
//! - Readers snapshot light / emissive entries under an epoch pin without taking the
//!   writer mutex. Stale generations return `None`. `emissive_rev` is loaded before the
//!   maps so a concurrent publish cannot pair old maps with a new revision.
//! - Writers serialize, apply [`VolatileVisualOverrides::apply_wire`] / [`VolatileVisualOverrides::clear`],
//!   then publish per-`component_id` slab updates. `emissive_rev` is Acquire/Release.
//! - Leave / scene-store reset clears both slabs and reclaims retired values.
//! - **s-1205:** dedicated-key / snapshot override apply checks tick and full-replaces
//!   under the same writer mutex, so a concurrent older snapshot cannot rewind a newer apply.
//!
//! # Non-guarantees
//! - GPU upload (`frame_sync`) or Ring 1 `SceneStore` mutation.
//!
//! # Lock order
//! Override writer → (`ConcurrentSlab` internal alloc lock). Readers take neither.
//! [`VolatileOverrideTable::apply_wire_at_tick`] may run a caller callback while holding the
//! writer; that callback may store acks / take `owned_prediction`, and must not re-enter this table.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use alchemy_pool::{ConcurrentSlab, SlotHandle};
use arc_swap::ArcSwap;

use crate::scene::pose_uniforms::{VisualOverrideEntry, VolatileVisualOverrides};

struct OverrideWriterState {
    view: VolatileVisualOverrides,
    light_handles: HashMap<u64, SlotHandle>,
    emissive_handles: HashMap<u64, SlotHandle>,
}

/// Concurrent override tables keyed by `component_id`.
pub struct VolatileOverrideTable {
    writer: Mutex<OverrideWriterState>,
    lights: ConcurrentSlab<f32>,
    light_index: ArcSwap<HashMap<u64, SlotHandle>>,
    emissive: ConcurrentSlab<[f32; 3]>,
    emissive_index: ArcSwap<HashMap<u64, SlotHandle>>,
    emissive_rev: AtomicU64,
    /// Last applied dedicated-key / snapshot override tick (`u64::MAX` = unset · s-1205).
    applied_tick: AtomicU64,
}

impl VolatileOverrideTable {
    /// Empty override tables.
    #[must_use]
    pub fn new() -> Self {
        Self {
            writer: Mutex::new(OverrideWriterState {
                view: VolatileVisualOverrides::default(),
                light_handles: HashMap::new(),
                emissive_handles: HashMap::new(),
            }),
            lights: ConcurrentSlab::new(),
            light_index: ArcSwap::from_pointee(HashMap::new()),
            emissive: ConcurrentSlab::new(),
            emissive_index: ArcSwap::from_pointee(HashMap::new()),
            emissive_rev: AtomicU64::new(0),
            applied_tick: AtomicU64::new(u64::MAX),
        }
    }

    /// Apply a verified Frame's override list (writer path).
    pub fn apply_wire<I>(&self, overrides: I)
    where
        I: IntoIterator<Item = VisualOverrideEntry>,
    {
        let mut guard = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.view.apply_wire(overrides);
        self.publish(&mut guard);
    }

    /// Full-replace overrides when `tick` is not older than the last apply (s-1205).
    ///
    /// Tick check, replace, and `then` run under the writer mutex so snapshot and
    /// dedicated-key threads cannot interleave an older table after a newer one.
    /// Returns `false` when the sample is stale (table unchanged, `then` not run).
    pub fn apply_wire_at_tick<I, F>(&self, tick: u64, overrides: I, then: F) -> bool
    where
        I: IntoIterator<Item = VisualOverrideEntry>,
        F: FnOnce(),
    {
        let mut guard = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let prev = self.applied_tick.load(Ordering::Acquire);
        if prev != u64::MAX && tick < prev {
            return false;
        }
        guard.view.apply_wire(overrides);
        self.publish(&mut guard);
        self.applied_tick.store(tick, Ordering::Release);
        then();
        true
    }

    /// Drop every override (Leave / host-generation / scene-store reset).
    pub fn clear(&self) {
        let mut guard = self
            .writer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.view.clear();
        self.applied_tick.store(u64::MAX, Ordering::Release);
        self.publish(&mut guard);
    }

    /// Lock-free snapshot for GPU material / light pack (clones the small maps).
    #[must_use]
    pub fn snapshot(&self) -> VolatileVisualOverrides {
        // Load rev first so a concurrent publish cannot pair old maps with a new rev
        // (MaterialTable dirty-skips on rev alone).
        let emissive_rev = self.emissive_rev.load(Ordering::Acquire);
        let light_pin = self.lights.pin();
        let emissive_pin = self.emissive.pin();
        let light_index = self.light_index.load_full();
        let emissive_index = self.emissive_index.load_full();
        let mut light_intensity = HashMap::with_capacity(light_index.len());
        for (&id, &handle) in light_index.iter() {
            if let Some(&value) = light_pin.get(handle) {
                light_intensity.insert(id, value);
            }
        }
        let mut material_emissive = HashMap::with_capacity(emissive_index.len());
        for (&id, &handle) in emissive_index.iter() {
            if let Some(&value) = emissive_pin.get(handle) {
                material_emissive.insert(id, value);
            }
        }
        VolatileVisualOverrides {
            emissive_rev,
            light_intensity,
            material_emissive,
        }
    }

    fn publish(&self, state: &mut OverrideWriterState) {
        publish_map(
            &self.lights,
            &self.light_index,
            &mut state.light_handles,
            &state.view.light_intensity,
        );
        publish_map(
            &self.emissive,
            &self.emissive_index,
            &mut state.emissive_handles,
            &state.view.material_emissive,
        );
        self.emissive_rev
            .store(state.view.emissive_rev, Ordering::Release);
        self.lights.reclaim();
        self.emissive.reclaim();
    }
}

impl Default for VolatileOverrideTable {
    fn default() -> Self {
        Self::new()
    }
}

fn publish_map<T: Copy + PartialEq>(
    slab: &ConcurrentSlab<T>,
    index: &ArcSwap<HashMap<u64, SlotHandle>>,
    handles: &mut HashMap<u64, SlotHandle>,
    next: &HashMap<u64, T>,
) {
    let mut index_changed = false;
    let pin = slab.pin();
    for (&id, &value) in next {
        if let Some(&handle) = handles.get(&id) {
            let unchanged = pin.get(handle).is_some_and(|cur| *cur == value);
            if unchanged {
                continue;
            }
            if slab.update(handle, value).is_err() {
                match slab.try_insert(value) {
                    Ok(fresh) => {
                        handles.insert(id, fresh);
                        index_changed = true;
                    }
                    Err(_) => {
                        log::warn!("override slab rejected reinsert for component {id}");
                        handles.remove(&id);
                        index_changed = true;
                    }
                }
            }
        } else {
            match slab.try_insert(value) {
                Ok(handle) => {
                    handles.insert(id, handle);
                    index_changed = true;
                }
                Err(_) => {
                    log::warn!("override slab full; dropping component {id}");
                }
            }
        }
    }
    drop(pin);
    let stale: Vec<u64> = handles
        .keys()
        .copied()
        .filter(|id| !next.contains_key(id))
        .collect();
    for id in stale {
        if let Some(handle) = handles.remove(&id) {
            let _ = slab.remove(handle);
            index_changed = true;
        }
    }
    if index_changed {
        index.store(Arc::new(handles.clone()));
    }
}
