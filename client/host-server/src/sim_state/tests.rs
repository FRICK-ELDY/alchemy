use super::*;
use alchemy_protocol::{SimEntity, SimState, RELEASE_LINEAR_SPEED_MAX};

fn entity(id: u32, x: f64, dx: f32) -> SimEntity {
    SimEntity {
        id,
        x,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        dx,
        dy: 0.0,
        dz: 0.0,
        drot_x: 0.0,
        drot_y: 0.0,
        drot_z: 0.0,
        holder: 0,
        flags: 0,
        sx: 1.0,
        sy: 1.0,
        sz: 1.0,
    }
}

#[test]
fn boot_mode_env_parse() {
    assert_eq!(
        HostBootMode::from_env_value(Some("planned_handover")).unwrap(),
        HostBootMode::PlannedHandover
    );
    assert_eq!(
        HostBootMode::from_env_value(Some("crash_promote")).unwrap(),
        HostBootMode::CrashPromote
    );
    assert_eq!(
        HostBootMode::from_env_value(None).unwrap(),
        HostBootMode::ColdStart
    );
    assert!(HostBootMode::from_env_value(Some("planned-handover")).is_err());
    assert!(HostBootMode::from_env_value(Some("nope")).is_err());
}

#[test]
fn expected_op_chain_hash_hex_parse_p1_4() {
    assert_eq!(parse_expected_op_chain_hash_hex(None).unwrap(), None);
    assert_eq!(parse_expected_op_chain_hash_hex(Some("")).unwrap(), None);
    assert_eq!(parse_expected_op_chain_hash_hex(Some("  ")).unwrap(), None);
    let hex = "aa".repeat(32);
    let parsed = parse_expected_op_chain_hash_hex(Some(&hex))
        .unwrap()
        .unwrap();
    assert_eq!(parsed, [0xAAu8; 32]);
    assert!(parse_expected_op_chain_hash_hex(Some("abcd")).is_err());
    assert!(parse_expected_op_chain_hash_hex(Some(&("zz".repeat(32)))).is_err());
}

#[test]
fn resolve_planned_expected_requires_world_hash_when_tip_advanced_p1_4() {
    let mut led = crate::live_edit::LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
    let _ = led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    });
    let mut sim_e = entity(10, 1.0, 0.0);
    sim_e.flags = 1;
    let bundle = export_planned_handover_bundle(
        SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![sim_e],
            ..Default::default()
        },
        &led,
        &alchemy_shared_sim::DualAstKernel::new(),
    );
    assert!(matches!(
        resolve_planned_expected_op_chain_hash(&bundle, None),
        Err(HandoverBundleError::MissingExpectedOpChainHash)
    ));
    assert_eq!(
        resolve_planned_expected_op_chain_hash(&bundle, Some(led.op_chain_hash)).unwrap(),
        led.op_chain_hash
    );
}

#[test]
fn apply_planned_handover_from_wire_fail_closed_without_scene_snapshot_p1_4() {
    let mut sim_e = entity(10, 1.0, 0.0);
    sim_e.flags = 1;
    let state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![sim_e],
        scene_snapshot: None,
        ..Default::default()
    };
    let mut led = crate::live_edit::LiveEditLedger::default();
    let mut ast = alchemy_shared_sim::DualAstKernel::new();
    let canonical = std::collections::HashSet::from([10u32]);
    assert_eq!(
        apply_planned_handover_from_wire(state, Some([1u8; 32]), &mut led, &mut ast, &canonical),
        Err(HandoverBundleError::MissingPlannedSceneSnapshot)
    );
}

#[test]
fn apply_planned_handover_from_wire_requires_world_hash_and_rejects_mismatch_p1_4() {
    let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
    assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
    let _ = outgoing_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    });
    let mut sim_e = entity(10, 1.0, 0.0);
    sim_e.flags = 1;
    let wire = export_planned_handover_bundle(
        SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![sim_e],
            ..Default::default()
        },
        &outgoing_led,
        &alchemy_shared_sim::DualAstKernel::new(),
    )
    .into_sim_state_wire();
    let canonical = std::collections::HashSet::from([10u32]);

    assert_eq!(
        apply_planned_handover_from_wire(
            wire.clone(),
            None,
            &mut crate::live_edit::LiveEditLedger::default(),
            &mut alchemy_shared_sim::DualAstKernel::new(),
            &canonical,
        ),
        Err(HandoverBundleError::MissingExpectedOpChainHash)
    );
    assert_eq!(
        apply_planned_handover_from_wire(
            wire.clone(),
            Some([0xFFu8; 32]),
            &mut crate::live_edit::LiveEditLedger::default(),
            &mut alchemy_shared_sim::DualAstKernel::new(),
            &canonical,
        ),
        Err(HandoverBundleError::OpChainHashMismatch {
            expected: [0xFFu8; 32],
            actual: outgoing_led.op_chain_hash,
        })
    );

    let mut led = crate::live_edit::LiveEditLedger::default();
    let mut ast = alchemy_shared_sim::DualAstKernel::new();
    let _ = apply_planned_handover_from_wire(
        wire,
        Some(outgoing_led.op_chain_hash),
        &mut led,
        &mut ast,
        &canonical,
    )
    .expect("matching world hash must restore");
    assert!(led.contains_entity(10));
    assert_eq!(led.op_chain_hash, outgoing_led.op_chain_hash);
}

#[test]
fn crash_fail_closed_unknown_without_snapshot() {
    let d = decide_boot(BootSource::Crash {
        last_good: vec![],
        snapshot: None,
    });
    match d {
        BootDecision::FailClosed { reason } => {
            assert!(reason.contains("last-good"));
        }
        BootDecision::Start { cold_manifest, .. } => {
            panic!("must not cold-start; cold_manifest={cold_manifest}");
        }
    }
}

#[test]
fn crash_handover_single_frame_velocity_zero() {
    let frame = LastGoodFrame {
        sim_tick: 3,
        net_tick: 1,
        entities: vec![entity(7, 1.0, 9.0)],
    };
    let d = decide_boot(BootSource::Crash {
        last_good: vec![frame],
        snapshot: None,
    });
    let BootDecision::Start {
        state: Some(state),
        cold_manifest: false,
        import: Some(SimStateImportKind::CrashPoseOnly),
    } = d
    else {
        panic!("expected start from single last-good");
    };
    assert_eq!(state.entities[0].dx, 0.0);
    assert_eq!(state.entities[0].dy, 0.0);
    assert_eq!(state.entities[0].dz, 0.0);
    assert_eq!(state.entities[0].flags, 0);
}

#[test]
fn crash_two_frames_approximates_delta() {
    let a = LastGoodFrame {
        sim_tick: 1,
        net_tick: 1,
        entities: vec![entity(1, 0.0, 0.0)],
    };
    let b = LastGoodFrame {
        sim_tick: 2,
        net_tick: 2,
        entities: vec![entity(1, 1.0, 0.0)],
    };
    let d = decide_boot(BootSource::Crash {
        last_good: vec![a, b],
        snapshot: None,
    });
    let BootDecision::Start {
        state: Some(state), ..
    } = d
    else {
        panic!("expected approx start");
    };
    // 1m over ~1/30s → ~30 m/s; scaled to 60Hz tick ≈ 0.5 m displacement.
    assert!(state.entities[0].dx > 0.0);
}

#[test]
fn quarantine_rejects_nan_and_overspeed() {
    let mut state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![entity(1, 0.0, 0.0)],
        ..Default::default()
    };
    assert!(quarantine_sim_state(&state, SimStateImportKind::CrashPoseOnly).is_ok());
    state.entities[0].dx = f32::NAN;
    assert!(matches!(
        quarantine_sim_state(&state, SimStateImportKind::CrashPoseOnly),
        Err(QuarantineError::NonFinite { .. })
    ));
    state.entities[0].dx = RELEASE_LINEAR_SPEED_MAX; // per-tick ≈ 20m → overspeed
    state.entities[0].dy = 0.0;
    state.entities[0].dz = 0.0;
    assert!(matches!(
        quarantine_sim_state(&state, SimStateImportKind::CrashPoseOnly),
        Err(QuarantineError::Overspeed { .. })
    ));
}

#[test]
fn planned_quarantine_rejects_all_zero_flags() {
    let mut state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![entity(1, 0.0, 0.0)],
        ..Default::default()
    };
    state.entities[0].flags = 0;
    assert!(matches!(
        quarantine_sim_state(&state, SimStateImportKind::Planned),
        Err(QuarantineError::MissingReadinessFlags { .. })
    ));
    state.entities[0].flags = 1; // ALLOCATED-ish non-zero
    assert!(quarantine_sim_state(&state, SimStateImportKind::Planned).is_ok());
}

#[test]
fn planned_handover_bundle_preserves_scene_store_dual_ast_and_op_chain_hash_s20() {
    let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
    assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
    assert!(outgoing_led
        .apply_attach_component(10, 501, alchemy_shared_sim::ComponentKind::Logic)
        .is_success());
    let commit = alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    };
    let _ = outgoing_led.bump_tip_sign_and_log(commit);
    let expected_hash = outgoing_led.op_chain_hash;

    let mut outgoing_ast = alchemy_shared_sim::DualAstKernel::new();
    let mut ast_state = alchemy_shared_sim::DualAstRuntimeState::default();
    ast_state.states.insert(
        501,
        alchemy_shared_sim::NodeRuntimeState {
            output: 1.0,
            prev_pulse: 3,
            prev_button_pulse: None,
            timer_accum_sec: 0.42,
            initialized: true,
            last_applied_output: Some(1.0),
        },
    );
    outgoing_ast.import_runtime_state(ast_state.clone());

    let mut sim_e = entity(10, 1.5, 0.0);
    sim_e.flags = 1;
    let sim_state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![sim_e],
        ..Default::default()
    };

    let bundle = export_planned_handover_bundle(sim_state, &outgoing_led, &outgoing_ast);

    // Fail-closed: mismatched op_chain_hash must be rejected.
    let bad_hash = [0xFF; 32];
    assert!(matches!(
        quarantine_planned_handover_bundle(&bundle, Some(bad_hash)),
        Err(HandoverBundleError::OpChainHashMismatch { .. })
    ));

    // Fail-closed: non-finite Dual-AST timer must be rejected.
    let mut corrupt_bundle = bundle.clone();
    corrupt_bundle
        .dual_ast_state
        .states
        .get_mut(&501)
        .unwrap()
        .timer_accum_sec = f32::NAN;
    assert!(matches!(
        quarantine_planned_handover_bundle(&corrupt_bundle, Some(expected_hash)),
        Err(HandoverBundleError::InvalidDualAstState { component_id: 501 })
    ));

    // Happy path: incoming host restores SceneStore, components, Dual-AST state, and op_chain_hash.
    let mut incoming_led = crate::live_edit::LiveEditLedger::default();
    let mut incoming_ast = alchemy_shared_sim::DualAstKernel::new();
    let canonical = std::collections::HashSet::from([10u32]);
    let restored_sim = apply_planned_handover_bundle(
        bundle,
        Some(expected_hash),
        &mut incoming_led,
        &mut incoming_ast,
        &canonical,
    )
    .expect("apply planned handover bundle");

    assert_eq!(restored_sim.entities.len(), 1);
    assert!(incoming_led.contains_entity(10));
    assert!(incoming_led.store().component(501).is_some());
    assert_eq!(incoming_led.op_chain_hash, expected_hash);
    assert_eq!(incoming_ast.export_runtime_state(), ast_state);
}

#[test]
fn planned_quarantine_rejects_tip_advanced_zero_hash_even_with_world_expectation_p1_4() {
    let mut led = crate::live_edit::LiveEditLedger::default();
    assert!(led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
    let _ = led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    });
    let mut sim_e = entity(10, 1.0, 0.0);
    sim_e.flags = 1;
    let mut bundle = export_planned_handover_bundle(
        SimState {
            protocol_pin: "pin".into(),
            room_id: "local".into(),
            entities: vec![sim_e],
            ..Default::default()
        },
        &led,
        &alchemy_shared_sim::DualAstKernel::new(),
    );
    bundle.room_snapshot.op_chain_hash = [0u8; 32];
    assert!(bundle.sim_state.scene_rev > 0);
    assert_eq!(
        quarantine_planned_handover_bundle(&bundle, Some([0u8; 32])),
        Err(HandoverBundleError::MissingOpChainHash)
    );
    assert_eq!(
        quarantine_planned_handover_bundle(&bundle, None),
        Err(HandoverBundleError::MissingOpChainHash)
    );
}

#[test]
fn s24_planned_handover_bundle_wire_roundtrip_preserves_dual_ast_and_scene() {
    let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
    assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Door".into()));
    assert!(outgoing_led
        .apply_attach_component(10, 501, alchemy_shared_sim::ComponentKind::Logic)
        .is_success());
    let mut outgoing_ast = alchemy_shared_sim::DualAstKernel::new();
    outgoing_ast.import_runtime_state(alchemy_shared_sim::DualAstRuntimeState {
        states: std::collections::BTreeMap::from([(
            501,
            alchemy_shared_sim::NodeRuntimeState {
                output: 0.75,
                prev_pulse: 2,
                prev_button_pulse: None,
                timer_accum_sec: 1.5,
                initialized: true,
                last_applied_output: Some(0.5),
            },
        )]),
        ..Default::default()
    });
    let expected_ast = outgoing_ast.export_runtime_state();
    let mut sim_e = entity(10, 1.0, 0.0);
    sim_e.flags = 1;
    let sim_state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![sim_e],
        ..Default::default()
    };
    let wire_sim = export_planned_handover_bundle(sim_state, &outgoing_led, &outgoing_ast)
        .into_sim_state_wire();
    assert_eq!(wire_sim.dual_ast_states.len(), 1);
    assert!(wire_sim.scene_snapshot.is_some());

    let decoded = PlannedHandoverBundle::from_sim_state_wire(wire_sim)
        .expect("wire SimState with scene_snapshot must decode into PlannedHandoverBundle");
    let mut incoming_led = crate::live_edit::LiveEditLedger::default();
    let mut incoming_ast = alchemy_shared_sim::DualAstKernel::new();
    let canonical = std::collections::HashSet::from([10u32]);
    let _ = apply_planned_handover_bundle(
        decoded,
        Some(outgoing_led.op_chain_hash),
        &mut incoming_led,
        &mut incoming_ast,
        &canonical,
    )
    .expect("wire roundtrip handover must pass quarantine");
    assert_eq!(incoming_ast.export_runtime_state(), expected_ast);
    assert!(incoming_led.store().component(501).is_some());
}

#[test]
fn s910_planned_handover_roundtrips_typed_formula_states_and_rejects_non_finite() {
    use alchemy_shared_sim::{
        DualAstKernel, DualAstRuntimeState, FormulaNodeRuntimeState, FormulaValue,
    };

    let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
    assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "FormulaRoot".into()));
    let mut outgoing_ast = DualAstKernel::new();
    let mut formula_states = std::collections::BTreeMap::new();
    formula_states.insert(
        701,
        FormulaNodeRuntimeState {
            value: Some(FormulaValue::Bool(true)),
            prev_pulse: 4,
            prev_button_pulse: Some(9),
            prev_grabbed: true,
            prev_contact: true,
            prev_gaze: false,
            timer_accum_sec: 0.35,
            initialized: true,
            last_applied_value: Some(FormulaValue::Vec3([1.0, 2.0, 3.0])),
            ..Default::default()
        },
    );
    formula_states.insert(
        702,
        FormulaNodeRuntimeState {
            value: Some(FormulaValue::Quat([0.0, 0.707, 0.0, 0.707])),
            prev_pulse: 0,
            prev_button_pulse: None,
            prev_grabbed: false,
            prev_contact: false,
            prev_gaze: true,
            timer_accum_sec: 0.0,
            initialized: true,
            last_applied_value: Some(FormulaValue::EntityRef(10)),
            ..Default::default()
        },
    );
    outgoing_ast.import_runtime_state(DualAstRuntimeState {
        states: std::collections::BTreeMap::new(),
        formula_states,
    });
    let expected = outgoing_ast.export_runtime_state();

    let mut sim_e = entity(10, 1.0, 0.0);
    sim_e.flags = 1;
    let sim_state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![sim_e],
        ..Default::default()
    };
    let wire_sim = export_planned_handover_bundle(sim_state.clone(), &outgoing_led, &outgoing_ast)
        .into_sim_state_wire();
    assert_eq!(wire_sim.dual_ast_states.len(), 2);
    assert!(alchemy_protocol::decode_limits::check_sim_state(&wire_sim).is_ok());

    let Some(decoded) = PlannedHandoverBundle::from_sim_state_wire(wire_sim) else {
        panic!("wire SimState must decode into PlannedHandoverBundle");
    };
    let mut incoming_led = crate::live_edit::LiveEditLedger::default();
    let mut incoming_ast = DualAstKernel::new();
    let canonical = std::collections::HashSet::from([10u32]);
    let res = apply_planned_handover_bundle(
        decoded,
        Some(outgoing_led.op_chain_hash),
        &mut incoming_led,
        &mut incoming_ast,
        &canonical,
    );
    assert!(res.is_ok());
    assert_eq!(incoming_ast.export_runtime_state(), expected);

    // Non-finite FormulaValue in handover bundle must fail closed with InvalidDualAstState.
    let mut bad_bundle =
        export_planned_handover_bundle(sim_state.clone(), &outgoing_led, &outgoing_ast);
    bad_bundle.dual_ast_state.formula_states.insert(
        703,
        FormulaNodeRuntimeState {
            value: Some(FormulaValue::Vec3([1.0, f32::NAN, 0.0])),
            initialized: true,
            ..Default::default()
        },
    );
    let err = quarantine_planned_handover_bundle(&bad_bundle, Some(outgoing_led.op_chain_hash));
    assert_eq!(
        err,
        Err(HandoverBundleError::InvalidDualAstState { component_id: 703 })
    );

    // s-1057: Delay pending queue survives planned handover wire roundtrip and rejects bad delays.
    let mut delay_state = DualAstRuntimeState::default();
    let mut delays = [0.0f32; alchemy_shared_sim::MAX_PENDING_DELAYS_PER_NODE];
    delays[0] = 0.25;
    delays[1] = 1.5;
    delay_state.formula_states.insert(
        704,
        FormulaNodeRuntimeState {
            initialized: true,
            pending_delays: delays,
            pending_delay_len: 2,
            ..Default::default()
        },
    );
    let mut delay_ast = DualAstKernel::new();
    delay_ast.import_runtime_state(delay_state.clone());
    let delay_wire =
        export_planned_handover_bundle(sim_state, &outgoing_led, &delay_ast).into_sim_state_wire();
    assert!(alchemy_protocol::decode_limits::check_sim_state(&delay_wire).is_ok());
    let Some(delay_decoded) = PlannedHandoverBundle::from_sim_state_wire(delay_wire) else {
        panic!("delay wire SimState must decode");
    };
    assert_eq!(delay_decoded.dual_ast_state, delay_state);
    assert!(
        quarantine_planned_handover_bundle(&delay_decoded, Some(outgoing_led.op_chain_hash))
            .is_ok()
    );

    // Negative / over-limit pending_delay_sec must be rejected fail-closed.
    let mut bad_delay = delay_decoded.clone();
    if let Some(st) = bad_delay.dual_ast_state.formula_states.get_mut(&704) {
        st.pending_delays[0] = -0.1;
    }
    assert_eq!(
        quarantine_planned_handover_bundle(&bad_delay, Some(outgoing_led.op_chain_hash)),
        Err(HandoverBundleError::InvalidDualAstState { component_id: 704 })
    );
    let mut over_delay = delay_decoded;
    if let Some(st) = over_delay.dual_ast_state.formula_states.get_mut(&704) {
        st.pending_delay_len = (alchemy_shared_sim::MAX_PENDING_DELAYS_PER_NODE + 1) as u8;
    }
    assert_eq!(
        quarantine_planned_handover_bundle(&over_delay, Some(outgoing_led.op_chain_hash)),
        Err(HandoverBundleError::InvalidDualAstState { component_id: 704 })
    );
}

#[test]
fn s25_crash_promote_selects_highest_valid_scene_rev_and_restores_ledger() {
    // Peer A has an older valid snapshot (rev 3).
    let mut peer_a_led = crate::live_edit::LiveEditLedger::default();
    assert!(peer_a_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Table".into()));
    let _ = peer_a_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    });
    let cand_a = CrashSceneCandidate {
        scene_rev: 3,
        room_snapshot: peer_a_led.room_snapshot(),
        duplicate_origins: peer_a_led.export_duplicate_origins(),
    };

    // Peer B has a newer valid snapshot (rev 7) with a Light component attached.
    let mut peer_b_led = crate::live_edit::LiveEditLedger::default();
    assert!(peer_b_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Table".into()));
    assert!(peer_b_led
        .apply_attach_component(10, 701, alchemy_shared_sim::ComponentKind::Light)
        .is_success());
    let _ = peer_b_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    });
    let expected_hash_b = peer_b_led.op_chain_hash;
    let cand_b = CrashSceneCandidate {
        scene_rev: 7,
        room_snapshot: peer_b_led.room_snapshot(),
        duplicate_origins: peer_b_led.export_duplicate_origins(),
    };

    // Peer C claims rev 99 but has a zero op_chain_hash -> must be rejected fail-closed.
    let mut bad_snap = peer_b_led.room_snapshot();
    bad_snap.op_chain_hash = [0u8; 32];
    let cand_c_corrupt = CrashSceneCandidate {
        scene_rev: 99,
        room_snapshot: bad_snap,
        duplicate_origins: vec![],
    };
    assert_eq!(
        quarantine_crash_scene_candidate(&cand_c_corrupt, Some(expected_hash_b)),
        Err(HandoverBundleError::MissingOpChainHash)
    );
    assert_eq!(
        quarantine_crash_scene_candidate(&cand_a, None),
        Err(HandoverBundleError::MissingExpectedOpChainHash)
    );

    // World expectation matches peer B; peer A mismatches and peer C is zero-hash.
    let chosen = select_best_crash_scene_candidate(
        vec![cand_a, cand_c_corrupt, cand_b],
        Some(expected_hash_b),
    )
    .expect("must select highest valid scene_rev candidate");
    assert_eq!(chosen.scene_rev, 7);

    let mut promoted_led = crate::live_edit::LiveEditLedger::default();
    let canonical = std::collections::HashSet::from([10u32]);
    let entities = vec![entity(10, 1.0, 0.0)];
    let new_tip = apply_crash_scene_promotion(
        &chosen,
        Some(expected_hash_b),
        &mut promoted_led,
        &canonical,
        &entities,
    )
    .expect("crash promotion must succeed");

    assert_eq!(new_tip, 7);
    assert_eq!(promoted_led.op_chain_hash, expected_hash_b);
    assert!(promoted_led.store().component(701).is_some());
}

#[test]
fn apply_best_crash_scene_promotion_wires_select_and_rejects_all_bad_p1_4() {
    let mut good_led = crate::live_edit::LiveEditLedger::default();
    assert!(good_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Table".into()));
    let _ = good_led.bump_tip_sign_and_log(alchemy_protocol::EditCommit {
        accepted: true,
        ..Default::default()
    });
    let expected = good_led.op_chain_hash;
    let good = CrashSceneCandidate {
        scene_rev: 4,
        room_snapshot: good_led.room_snapshot(),
        duplicate_origins: good_led.export_duplicate_origins(),
    };
    let mut bad_snap = good.room_snapshot.clone();
    bad_snap.op_chain_hash = [0u8; 32];
    let bad = CrashSceneCandidate {
        scene_rev: 99,
        room_snapshot: bad_snap,
        duplicate_origins: vec![],
    };

    let mut led = crate::live_edit::LiveEditLedger::default();
    let canonical = std::collections::HashSet::from([10u32]);
    let entities = vec![entity(10, 1.0, 0.0)];

    // Tip advanced without world expectation → fail-closed.
    assert_eq!(
        apply_best_crash_scene_promotion(
            vec![good.clone()],
            None,
            &mut crate::live_edit::LiveEditLedger::default(),
            &canonical,
            &entities,
        ),
        Err(HandoverBundleError::MissingExpectedOpChainHash)
    );

    // Mismatch expected hash → no valid candidate after quarantine.
    assert_eq!(
        apply_best_crash_scene_promotion(
            vec![good.clone()],
            Some([0xFFu8; 32]),
            &mut crate::live_edit::LiveEditLedger::default(),
            &canonical,
            &entities,
        ),
        Err(HandoverBundleError::NoValidCrashSceneCandidate)
    );

    let tip = apply_best_crash_scene_promotion(
        vec![bad.clone(), good],
        Some(expected),
        &mut led,
        &canonical,
        &entities,
    )
    .expect("valid candidate must promote")
    .expect("Some tip");
    assert_eq!(tip, 4);
    assert_eq!(led.op_chain_hash, expected);

    // Zero-hash advanced tip still rejected even with a world expectation.
    assert_eq!(
        apply_best_crash_scene_promotion(
            vec![bad],
            Some(expected),
            &mut crate::live_edit::LiveEditLedger::default(),
            &canonical,
            &entities,
        ),
        Err(HandoverBundleError::NoValidCrashSceneCandidate)
    );
    assert_eq!(
        apply_best_crash_scene_promotion(
            vec![],
            None,
            &mut crate::live_edit::LiveEditLedger::default(),
            &canonical,
            &entities,
        )
        .unwrap(),
        None
    );
}

#[test]
fn planned_handover_prev_contact_and_gaze_suppresses_spurious_refire() {
    use alchemy_protocol::edit_field_id;
    use alchemy_shared_sim::{
        ComponentKind, CrdtOp, DualAstKernel, FormulaOp, FormulaTriggerInputs, FormulaValueType,
        OpTimestamp, PropValue,
    };

    let mut outgoing_led = crate::live_edit::LiveEditLedger::default();
    assert!(outgoing_led.note_spawn_with_parent(10, 0, 0, [1.0; 4], "Sensor".into()));
    assert!(outgoing_led.note_spawn_with_parent(20, 0, 0, [1.0; 4], "Door".into()));
    let mut lamport = 10u64;
    let mut ts = || {
        lamport += 1;
        OpTimestamp::new(lamport, 1)
    };
    let s = outgoing_led.store_mut();
    assert!(s
        .apply(CrdtOp::SpawnNode {
            node: 100,
            parent: None,
            ts: ts()
        })
        .is_success());
    assert!(s
        .apply(CrdtOp::AttachComponent {
            owner: 100,
            component_id: 1000,
            kind: ComponentKind::FormulaRoot,
            ts: ts(),
        })
        .is_success());
    for (slot, cid, op) in [
        (101, 1001, FormulaOp::Const),
        (102, 1002, FormulaOp::OnContactEnter),
        (103, 1003, FormulaOp::SetNodeActive),
        (104, 1004, FormulaOp::OnGazeEnter),
        (105, 1005, FormulaOp::SetNodeActive),
    ] {
        assert!(s
            .apply(CrdtOp::SpawnNode {
                node: slot,
                parent: Some(100),
                ts: ts()
            })
            .is_success());
        assert!(s
            .apply(CrdtOp::AttachComponent {
                owner: slot,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts: ts(),
            })
            .is_success());
        assert!(s
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: ts(),
            })
            .is_success());
        assert!(s
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
                value: PropValue::U32(FormulaValueType::Bool as u32),
                ts: ts(),
            })
            .is_success());
    }
    for (cid, key, val) in [
        (
            1001,
            edit_field_id::FORMULA_NODE_CONST_U32,
            PropValue::U32(1),
        ),
        (
            1002,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(10),
        ),
        (
            1003,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(1002),
        ),
        (
            1003,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1001),
        ),
        (
            1003,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            PropValue::EntityRef(20),
        ),
        (
            1004,
            edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
            PropValue::EntityRef(10),
        ),
        (
            1005,
            edit_field_id::FORMULA_NODE_IMPULSE_IN,
            PropValue::ComponentRef(1004),
        ),
        (
            1005,
            edit_field_id::FORMULA_NODE_IN_A,
            PropValue::ComponentRef(1001),
        ),
        (
            1005,
            edit_field_id::FORMULA_NODE_TARGET_ENTITY,
            PropValue::EntityRef(20),
        ),
    ] {
        assert!(s
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: key,
                value: val,
                ts: ts(),
            })
            .is_success());
    }

    // Outgoing host establishes baseline (contact=false, gaze=false), then enters both -> fires once.
    let mut outgoing_ast = DualAstKernel::new();
    let _ = outgoing_ast.step_split_with_triggers(
        outgoing_led.store(),
        1.0 / 60.0,
        FormulaTriggerInputs::default(),
    );
    let active = FormulaTriggerInputs {
        grabbed_entities: &[],
        contacted_entities: &[10],
        gazed_entities: &[10],
    };
    let entered = outgoing_ast.step_split_with_triggers(outgoing_led.store(), 1.0 / 60.0, active);
    assert_eq!(entered.ring1.len(), 2);

    // Export wire SimState, verify decode_limits, and restore into incoming host.
    let mut e10 = entity(10, 1.0, 0.0);
    e10.flags = 1;
    let mut e20 = entity(20, 2.0, 0.0);
    e20.flags = 1;
    let sim_state = SimState {
        protocol_pin: "pin".into(),
        room_id: "local".into(),
        entities: vec![e10, e20],
        ..Default::default()
    };
    let wire_sim = export_planned_handover_bundle(sim_state, &outgoing_led, &outgoing_ast)
        .into_sim_state_wire();
    assert!(alchemy_protocol::decode_limits::check_sim_state(&wire_sim).is_ok());
    let Some(decoded) = PlannedHandoverBundle::from_sim_state_wire(wire_sim) else {
        panic!("wire SimState must decode into PlannedHandoverBundle");
    };

    let mut incoming_led = crate::live_edit::LiveEditLedger::default();
    let mut incoming_ast = DualAstKernel::new();
    let canonical = std::collections::HashSet::from([10u32, 20u32]);
    let res = apply_planned_handover_bundle(
        decoded,
        Some(outgoing_led.op_chain_hash),
        &mut incoming_led,
        &mut incoming_ast,
        &canonical,
    );
    assert!(res.is_ok(), "handover apply failed: {res:?}");

    // Incoming host continues with same active contact+gaze -> MUST NOT re-fire OnContactEnter / OnGazeEnter.
    let after = incoming_ast.step_split_with_triggers(incoming_led.store(), 1.0 / 60.0, active);
    assert!(
        after.ring1.is_empty(),
        "handover must preserve prev_contact/prev_gaze and suppress spurious refire, got {:?}",
        after.ring1
    );
}
