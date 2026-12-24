//! Dual-AST reactive Logic evaluation and Ring 1 / Ring 2 effect dispatch (S15/S24).

use super::super::HostLoop;

impl HostLoop {
    /// Evaluate sandboxed Dual-AST reactive Logic & Formula graphs and apply Ring 1 / Ring 2 effects (S15/S24/s-910/s-1112).
    pub(super) fn step_dual_ast(&mut self, occupied: &[Option<String>], slot_count: usize) {
        self.grabbed_entities_scratch.clear();
        for slot in 0..self.slot_grab_leases.len() {
            if let Some(eid) = self.physics.grab_entity_id(slot) {
                if !self.grabbed_entities_scratch.contains(&eid) {
                    self.grabbed_entities_scratch.push(eid);
                }
            }
        }
        self.logic_r1_scratch.clear();
        self.logic_r2_scratch.clear();
        self.logic_visual_overrides_scratch.clear();
        self.logic_ops_scratch.clear();

        let broadcast_tip = {
            let mut led = match self.live_edit.lock() {
                Ok(g) => g,
                Err(_) => {
                    log::error!("LiveEditLedger poisoned on Dual-AST tick; aborting host");
                    std::process::exit(78);
                }
            };
            self.dual_ast.collect_active_trigger_targets(
                led.store(),
                &mut self.contact_targets_scratch,
                &mut self.gaze_targets_scratch,
            );
            self.physics.collect_contacted_entities_into(
                occupied,
                slot_count,
                &self.contact_targets_scratch,
                &mut self.contacted_entities_scratch,
            );
            self.physics.collect_gazed_entities_into(
                occupied,
                slot_count,
                &self.gaze_targets_scratch,
                &mut self.gazed_entities_scratch,
            );
            let split = self.dual_ast.step_split_with_triggers(
                led.store(),
                self.dt,
                alchemy_shared_sim::FormulaTriggerInputs {
                    grabbed_entities: &self.grabbed_entities_scratch,
                    contacted_entities: &self.contacted_entities_scratch,
                    gazed_entities: &self.gazed_entities_scratch,
                },
            );
            for eff in split.ring2 {
                match eff {
                    alchemy_shared_sim::VolatileRing2Effect::SetEntityTransformDelta {
                        entity_id,
                        delta_pos_y,
                        delta_yaw_rad,
                    } => {
                        self.logic_r2_scratch
                            .push((*entity_id, *delta_pos_y, *delta_yaw_rad));
                    }
                    // S24: Ring 2 volatile light/emissive overrides bypass Ring 1 CRDT and are
                    // delivered over `RenderFrame.visual_overrides` without bumping `scene_rev`.
                    alchemy_shared_sim::VolatileRing2Effect::SetLightIntensityOverride {
                        component_id,
                        intensity,
                    } => {
                        if intensity.is_finite() {
                            self.logic_visual_overrides_scratch.push(
                                alchemy_protocol::VolatileVisualOverride {
                                    component_id: *component_id,
                                    kind: 1,
                                    v0: *intensity,
                                    v1: 0.0,
                                    v2: 0.0,
                                },
                            );
                        }
                    }
                    alchemy_shared_sim::VolatileRing2Effect::SetMaterialEmissiveOverride {
                        component_id,
                        emissive_rgb,
                    } => {
                        if emissive_rgb.iter().all(|v| v.is_finite()) {
                            self.logic_visual_overrides_scratch.push(
                                alchemy_protocol::VolatileVisualOverride {
                                    component_id: *component_id,
                                    kind: 2,
                                    v0: emissive_rgb[0],
                                    v1: emissive_rgb[1],
                                    v2: emissive_rgb[2],
                                },
                            );
                        }
                    }
                }
            }
            for (eff, &src_eid) in split.ring1.iter().zip(split.ring1_sources.iter()) {
                self.logic_r1_scratch.push((eff.to_logic_effect(), src_eid));
            }
            for (eff, src_eid) in &self.logic_r1_scratch {
                if let Some(op) = led.apply_logic_ring1_effect(eff, *src_eid) {
                    self.logic_ops_scratch.push(op);
                }
            }
            if !self.logic_ops_scratch.is_empty() {
                let commit = if let Some(ref pubber) = self.live_commit {
                    pubber.make_host_ops_commit(&self.logic_ops_scratch)
                } else {
                    alchemy_protocol::EditCommit {
                        accepted: true,
                        ops: self.logic_ops_scratch.clone(),
                        ..Default::default()
                    }
                };
                Some(led.bump_tip_sign_and_log(commit))
            } else {
                None
            }
        };

        if let Some(signed) = broadcast_tip {
            if let Some(ref pubber) = self.live_commit {
                pubber.put_signed_commit(&signed);
            }
            self.logic_ops_scratch.clear();
        }

        if !self.logic_r2_scratch.is_empty() {
            for &(eid, dy, yaw) in &self.logic_r2_scratch {
                let _ = self.physics.queue_logic_transform_delta(eid, dy, yaw);
            }
        }
    }
}
