//! Dual-AST Ring 2 rest-pose cache maintenance and relative transform delta queueing (S15).

use super::super::*;

impl PhysicsWorld {
    /// Clear any cached Dual-AST rest pose for `entity_id` and its descendants (despawn/grab/reparent · S15).
    pub fn clear_logic_base_pose(&mut self, entity_id: u32) {
        self.logic_base_poses.remove(&entity_id);
        let Some(&anc_handle) = self.entity_rows.get(&entity_id) else {
            return;
        };
        let anc_row = anc_handle.row_id;
        let entity_rows = &self.entity_rows;
        let parent_of = &self.topo.parent_of;
        self.logic_base_poses.retain(|&eid, _| {
            let Some(&h) = entity_rows.get(&eid) else {
                return false;
            };
            let mut cur = h.row_id;
            for _ in 0..alchemy_shared_sim::MAX_PARENT_HOPS {
                let p = parent_of.get(cur as usize).copied().unwrap_or(u32::MAX);
                if p == u32::MAX {
                    return true;
                }
                if p == anc_row {
                    return false;
                }
                cur = p;
            }
            true
        });
    }

    /// Re-anchor Dual-AST rest pose for `entity_id` and any descendants after a manual Inspector
    /// `POS_Y` or `ROT_QUAT` edit so doors edited while open (or moved via parent) do not drift (S15).
    pub fn reanchor_logic_base_pose(&mut self, entity_id: u32, field_id: u32) {
        if !matches!(
            field_id,
            alchemy_protocol::edit_field_id::POS_Y | alchemy_protocol::edit_field_id::ROT_QUAT
        ) || self.logic_base_poses.is_empty()
        {
            return;
        }
        let Some(&anc_handle) = self.entity_rows.get(&entity_id) else {
            return;
        };
        let anc_row = anc_handle.row_id;
        let entity_rows = &self.entity_rows;
        let parent_of = &self.topo.parent_of;
        let transforms = &self.world.curr.world_transforms;

        for (&eid, entry) in &mut self.logic_base_poses {
            let Some(&h) = entity_rows.get(&eid) else {
                continue;
            };
            let mut affected = h.row_id == anc_row;
            if !affected {
                let mut cur = h.row_id;
                for _ in 0..alchemy_shared_sim::MAX_PARENT_HOPS {
                    let p = parent_of.get(cur as usize).copied().unwrap_or(u32::MAX);
                    if p == u32::MAX {
                        break;
                    }
                    if p == anc_row {
                        affected = true;
                        break;
                    }
                    cur = p;
                }
            }
            if !affected {
                continue;
            }
            let Some(xf) = transforms.get(h.row_id as usize) else {
                continue;
            };
            match field_id {
                alchemy_protocol::edit_field_id::POS_Y => {
                    entry.base_y = xf.position[1] - f64::from(entry.applied_dy);
                }
                alchemy_protocol::edit_field_id::ROT_QUAT => {
                    // Invert q_yaw(applied_yaw) from current rotation: base = q_yaw(-applied_yaw) * cur
                    let half = -f64::from(entry.applied_yaw) * 0.5;
                    let (sy, cy) = half.sin_cos();
                    let [cx, cy_q, cz, cw] = [
                        f64::from(xf.rotation[0]),
                        f64::from(xf.rotation[1]),
                        f64::from(xf.rotation[2]),
                        f64::from(xf.rotation[3]),
                    ];
                    let rx = cy * cx + sy * cz;
                    let ry = cy * cy_q + sy * cw;
                    let rz = cy * cz - sy * cx;
                    let rw = cy * cw - sy * cy_q;
                    let norm = (rx * rx + ry * ry + rz * rz + rw * rw).sqrt();
                    if norm > 1e-9 && norm.is_finite() {
                        entry.base_rot = [rx / norm, ry / norm, rz / norm, rw / norm];
                    }
                }
                _ => {}
            }
        }
    }

    /// Queue a Dual-AST Ring 2 relative transform offset (`MoveDoorY` / `RotateDoorYaw` · S15).
    ///
    /// Must be called **before** [`Self::step_dt`] so `apply_pending_inspector_pos`,
    /// `step3_hierarchy_resolve`, Arena publish, and MVCC `absorb_sheet_dirty_into_wire` all run
    /// in the canonical tick order. `None` axes are left untouched so Y and Yaw compose cleanly.
    pub fn queue_logic_transform_delta(
        &mut self,
        entity_id: u32,
        delta_pos_y: Option<f32>,
        delta_yaw_rad: Option<f32>,
    ) -> bool {
        if delta_pos_y.is_some_and(|v| !v.is_finite())
            || delta_yaw_rad.is_some_and(|v| !v.is_finite())
        {
            return false;
        }
        if delta_pos_y.is_none() && delta_yaw_rad.is_none() {
            return false;
        }
        if self.is_grabbed_or_has_grabbed_relative(entity_id) {
            return false;
        }
        let Some(&handle) = self.entity_rows.get(&entity_id) else {
            return false;
        };
        let row = handle.row_id as usize;
        let Some(xf) = self.world.curr.world_transforms.get(row) else {
            return false;
        };
        let entry = self
            .logic_base_poses
            .entry(entity_id)
            .or_insert_with(|| LogicBasePose {
                base_y: xf.position[1],
                base_rot: [
                    f64::from(xf.rotation[0]),
                    f64::from(xf.rotation[1]),
                    f64::from(xf.rotation[2]),
                    f64::from(xf.rotation[3]),
                ],
                applied_dy: 0.0,
                applied_yaw: 0.0,
            });

        let mut queued = false;
        if let Some(dy) = delta_pos_y {
            let target_y = entry.base_y + f64::from(dy);
            if target_y.is_finite() {
                entry.applied_dy = dy;
                self.pending_pos.push((entity_id, 1, target_y));
                queued = true;
            }
        }
        if let Some(yaw) = delta_yaw_rad {
            let half = f64::from(yaw) * 0.5;
            let (sy, cy) = half.sin_cos();
            // q_yaw = (0, sy, 0, cy); compose target_rot = q_yaw * base_rot
            let [bx, by, bz, bw] = entry.base_rot;
            let rx = cy * bx + sy * bz;
            let ry = cy * by + sy * bw;
            let rz = cy * bz - sy * bx;
            let rw = cy * bw - sy * by;
            let norm = (rx * rx + ry * ry + rz * rz + rw * rw).sqrt();
            if norm > 1e-9 && norm.is_finite() {
                entry.applied_yaw = yaw;
                self.pending_rot
                    .push((entity_id, [rx / norm, ry / norm, rz / norm, rw / norm]));
                queued = true;
            }
        }
        queued
    }
}
