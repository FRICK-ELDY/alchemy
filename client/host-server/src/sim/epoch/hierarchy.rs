//! FlatTopology sizing, local transform maintenance, and Step 3 depth-bucket hierarchy resolve.

use super::super::*;

impl PhysicsWorld {
    /// Grow/shrink `topo.parent_of` to sheet length **without wiping** existing parents.
    /// New rows become world roots (`u32::MAX`). Never replaces the whole vec with `flat_roots`
    /// when length already differs after spawn (that discarded creative Reparents).
    pub(in crate::sim) fn ensure_topo_len(&mut self) {
        let n = self.world.curr.len();
        let cur = self.topo.parent_of.len();
        if cur == n {
            self.ensure_locals_len(n);
            return;
        }
        if cur == 0 {
            self.topo = FlatTopology::flat_roots(n);
            self.ensure_locals_len(n);
            return;
        }
        if cur < n {
            self.topo.parent_of.resize(n, u32::MAX);
            if let Err(e) = self.topo.rebuild() {
                log::warn!("topo rebuild after grow failed: {e:?}");
            }
            self.ensure_locals_len(n);
            return;
        }
        // Sheet shorter (tombstones / freelist): truncate only; keep remaining links.
        self.topo.parent_of.truncate(n);
        if let Err(e) = self.topo.rebuild() {
            log::warn!("topo rebuild after shrink failed: {e:?}");
        }
        self.ensure_locals_len(n);
    }

    /// Keep `local_transforms` parallel to sheet length (x00ef). New rows copy world.
    pub(in crate::sim) fn ensure_locals_len(&mut self, n: usize) {
        let cur = self.local_transforms.len();
        if cur < n {
            self.local_transforms.reserve(n - cur);
            for i in cur..n {
                let xf = if i < self.world.curr.world_transforms.len() {
                    self.world.curr.world_transforms[i]
                } else {
                    WorldTransformf64::identity_at([0.0, 0.0, 0.0])
                };
                self.local_transforms.push(xf);
            }
        } else if cur > n {
            self.local_transforms.truncate(n);
        }
    }

    /// Contract A: keep current world poses, rebuild locals from `topo` (x00ef).
    pub(in crate::sim) fn refresh_locals_preserve_world(&mut self) {
        let n = self.world.curr.len().min(self.topo.parent_of.len());
        self.ensure_locals_len(n);
        for i in 0..n {
            let world = self.world.curr.world_transforms[i];
            let parent = self.topo.parent_of[i];
            if parent == u32::MAX {
                self.local_transforms[i] = world;
            } else if (parent as usize) < self.world.curr.world_transforms.len() {
                let (local, needs_tp) = recompute_local_from_world(
                    &self.world.curr.world_transforms[parent as usize],
                    &world,
                );
                self.local_transforms[i] = local;
                if needs_tp {
                    self.queue_teleport_row(i as u32);
                }
            } else {
                self.local_transforms[i] = world;
            }
        }
    }

    /// Ring2 Step 3 (x00ef): one depth-bucket pass —
    /// finalize ancestors → dirty parented invert against **finalized** parent →
    /// compose pos/scale. Avoids G-move + idle-P + dirty-C absolute drift.
    pub(in crate::sim) fn step3_hierarchy_resolve(&mut self) {
        let n = self.world.curr.len();
        if n == 0 || self.topo.parent_of.len() != n {
            return;
        }
        self.ensure_locals_len(n);
        self.dirty_rows_scratch.clear();
        self.dirty_rows_scratch
            .extend(self.world.curr.iter_dirty_rows());
        self.dirty_mask_scratch.clear();
        self.dirty_mask_scratch.resize(n, false);
        for &row in &self.dirty_rows_scratch {
            let i = row as usize;
            if i < n {
                self.dirty_mask_scratch[i] = true;
            }
        }
        if let Err(e) = resolve_hierarchy_depth_bucket(
            &self.topo,
            &mut self.local_transforms,
            &mut self.world.curr,
            &self.dirty_mask_scratch,
            &mut self.hierarchy_teleport_scratch,
        ) {
            log::warn!("depth-bucket hierarchy resolve failed: {e:?}");
            return;
        }
        // Index loop keeps `hierarchy_teleport_scratch` capacity (avoid per-tick realloc).
        for i in 0..self.hierarchy_teleport_scratch.len() {
            let row = self.hierarchy_teleport_scratch[i];
            self.queue_teleport_row(row);
        }
        self.hierarchy_teleport_scratch.clear();
        // s-1122: write hierarchy-composed dirty rows directly onto Arena Work.
        self.dirty_rows_scratch.clear();
        self.dirty_rows_scratch
            .extend(self.world.curr.iter_dirty_rows());
        for i in 0..self.dirty_rows_scratch.len() {
            let row = self.dirty_rows_scratch[i];
            self.write_row_to_arena_work(row);
        }
    }
}
