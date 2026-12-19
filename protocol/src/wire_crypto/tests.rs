use super::*;

#[test]
fn input_roundtrip_sign_verify() {
    let key = generate_signing_key();
    let mut event = InputEvent {
        room_token: "jwt".into(),
        client_time_ms: 1,
        move_x: 0.1,
        move_y: 0.0,
        move_z: -0.2,
        buttons: 0,
        grab_entity_id: 0,
        aim_x: 0.0,
        aim_y: 1.0,
        aim_z: 0.0,
        leave: false,
        session_pub: public_key_bytes(&key),
        intent_seq: 1,
        intent_sig: vec![],
        ..Default::default()
    };
    sign_input(&key, &mut event);
    assert!(verify_input(&event).is_ok());

    event.move_x = 0.9;
    assert!(verify_input(&event).is_err());
}

#[test]
fn frame_roundtrip_sign_verify() {
    let key = generate_signing_key();
    let mut frame = RenderFrame {
        tick: 7,
        host_time_ms: 100,
        upserts: vec![crate::entity_at(1, 1.0, 2.0, 3.0, 1.0, 1.0, 1.0, 1.0)],
        removes: vec![],
        host_sig: vec![],
        ..Default::default()
    };
    sign_frame(&key, &mut frame);
    assert!(verify_frame(&public_key_bytes(&key), &frame).is_ok());
    assert!(verify_frame(&[0u8; 32], &frame).is_err());
}

#[test]
fn frame_visual_overrides_are_covered_by_host_sig() {
    let key = generate_signing_key();
    let mut frame = RenderFrame {
        tick: 7,
        host_time_ms: 100,
        upserts: vec![crate::entity_at(1, 1.0, 2.0, 3.0, 1.0, 1.0, 1.0, 1.0)],
        removes: vec![],
        host_sig: vec![],
        visual_overrides: vec![crate::VolatileVisualOverride {
            component_id: 9,
            kind: 1,
            v0: 1.25,
            v1: 0.0,
            v2: 0.0,
        }],
        ..Default::default()
    };
    sign_frame(&key, &mut frame);
    let host_pub = public_key_bytes(&key);
    assert!(verify_frame(&host_pub, &frame).is_ok());

    frame.visual_overrides[0].v0 = 9.0;
    assert!(verify_frame(&host_pub, &frame).is_err());
}

#[test]
fn rejects_non_finite_entity() {
    let mut e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
    assert!(entity_is_finite(&e));
    e.x = f64::NAN;
    assert!(!entity_is_finite(&e));
    e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
    e.qw = f64::INFINITY;
    assert!(!entity_is_finite(&e));
    e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
    e.sx = f64::NAN;
    assert!(!entity_is_finite(&e));
    e = crate::entity_at(1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0);
    e.qx = 0.0;
    e.qy = 0.0;
    e.qz = 0.0;
    e.qw = 0.0;
    assert!(!entity_is_finite(&e));
}

#[test]
fn presence_roundtrip_sign_verify() {
    let key = generate_signing_key();
    let mut state = PresenceState {
        revision: 3,
        assignments: vec![],
        protocol_pin: crate::PROTOCOL_PIN.into(),
        host_sig: vec![],
        host_generation: 1,
    };
    sign_presence(&key, &mut state);
    assert!(verify_presence(&public_key_bytes(&key), &state).is_ok());
    assert!(verify_presence(&[0u8; 32], &state).is_err());
}

#[test]
fn edit_proposal_commit_roundtrip_sign_verify() {
    use crate::edit_op::Op;
    use crate::{EditDespawn, EditOp, EditSpawn};

    let session = generate_signing_key();
    let host = generate_signing_key();
    let mut proposal = EditProposal {
        session_pub: public_key_bytes(&session),
        control_seq: 3,
        base_scene_rev: 7,
        op_id: 42,
        ops: vec![EditOp {
            op: Some(Op::Spawn(EditSpawn {
                blake3: "a".repeat(64),
                x: 1.0,
                y: 1.5,
                z: 2.0,
                qx: 0.0,
                qy: 0.0,
                qz: 0.0,
                qw: 1.0,
                sx: 1.0,
                sy: 1.0,
                sz: 1.0,
                spawn_ticket: "test.spawn.ticket".into(),
            })),
        }],
        sig: vec![],
        room_id: "local".into(),
    };
    sign_edit_proposal(&session, &mut proposal);
    assert!(verify_edit_proposal(&proposal).is_ok());
    proposal.room_id = "other".into();
    assert!(verify_edit_proposal(&proposal).is_err());
    proposal.room_id = "local".into();
    proposal.control_seq += 1;
    assert!(verify_edit_proposal(&proposal).is_err());

    let mut commit = EditCommit {
        scene_rev: 8,
        op_id: 42,
        author_session_pub: public_key_bytes(&session),
        accepted: true,
        reject_reason: 0,
        ops: vec![EditOp {
            op: Some(Op::Despawn(EditDespawn { entity_id: 9 })),
        }],
        host_sig: vec![],
        lease_holder_actor_id: 0,
        op_chain_hash: vec![],
        host_epoch: 0,
    };
    sign_edit_commit(&host, &mut commit);
    assert!(verify_edit_commit(&public_key_bytes(&host), &commit).is_ok());
    assert!(verify_edit_commit(&[0u8; 32], &commit).is_err());
}

#[test]
fn sim_state_roundtrip_sign_verify() {
    let key = generate_signing_key();
    let mut state = SimState {
        protocol_pin: crate::PROTOCOL_PIN.into(),
        room_id: "local".into(),
        host_generation: 1,
        scene_rev: 2,
        sim_tick: 10,
        net_tick: 5,
        entities: vec![SimEntity {
            id: 1,
            x: 1.0,
            y: 2.0,
            z: 3.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
            qw: 1.0,
            dx: 0.1,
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
        }],
        host_sig: vec![],
        scene_snapshot: None,
        dual_ast_states: vec![],
    };
    assert!(sim_state_entities_finite(&state));
    sign_sim_state(&key, &mut state);
    assert!(verify_sim_state(&public_key_bytes(&key), &state).is_ok());
    assert!(verify_sim_state(&[0u8; 32], &state).is_err());
    state.entities[0].x = 9.0;
    assert!(verify_sim_state(&public_key_bytes(&key), &state).is_err());
}

#[test]
fn input_event_grab_rot_tamper_rejected() {
    let key = generate_signing_key();
    let mut ev = InputEvent {
        session_pub: public_key_bytes(&key).to_vec(),
        intent_seq: 1,
        buttons: crate::input_buttons::GRAB,
        grab_entity_id: 10,
        grab_rot_x: 0.0,
        grab_rot_y: std::f32::consts::FRAC_1_SQRT_2,
        grab_rot_z: 0.0,
        grab_rot_w: std::f32::consts::FRAC_1_SQRT_2,
        ..Default::default()
    };
    sign_input(&key, &mut ev);
    assert!(verify_input(&ev).is_ok());

    ev.grab_rot_y = -std::f32::consts::FRAC_1_SQRT_2;
    assert!(verify_input(&ev).is_err());
}

#[test]
fn sim_entity_rejects_non_finite() {
    let mut e = SimEntity {
        id: 1,
        x: 0.0,
        y: 0.0,
        z: 0.0,
        qx: 0.0,
        qy: 0.0,
        qz: 0.0,
        qw: 1.0,
        dx: 0.0,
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
    };
    assert!(sim_entity_is_finite(&e));
    e.dx = f32::NAN;
    assert!(!sim_entity_is_finite(&e));
    e.dx = 0.0;
    e.sx = -1.0;
    assert!(!sim_entity_is_finite(&e));
    e.sx = f32::INFINITY;
    assert!(!sim_entity_is_finite(&e));
}
