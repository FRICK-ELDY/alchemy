//! Integration test verifying zero heap allocations on steady 60Hz Formula ticks (s-910).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentKind, CrdtOp, DualAstKernel, FormulaFieldChannel, FormulaOp, FormulaTriggerInputs,
    FormulaValueType, OpTimestamp, PropValue, SceneStore, VolatileRing2Effect,
};

struct CountingAlloc;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

// SAFETY: CountingAlloc forwards all allocation/deallocation calls directly to `std::alloc::System`
// without altering alignment, layout, or pointer validity.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAlloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if COUNTING.load(Ordering::Relaxed) {
            ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        }
        // SAFETY: Delegates directly to `System::alloc` with the caller-provided `layout`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` and `layout` were originally returned by `System::alloc` via `Self::alloc`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

#[test]
fn steady_60hz_formula_dataflow_and_impulse_ticks_perform_zero_heap_allocations() {
    let mut store = SceneStore::new();
    let mut lamport = 0u64;
    let mut next_ts = || {
        lamport += 1;
        OpTimestamp {
            lamport,
            actor_id: 1,
        }
    };

    // External Slider + Light + Grabbable entity.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 10,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 500,
            kind: ComponentKind::Slider,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 500,
            prop_key: edit_field_id::SLIDER_VALUE,
            value: PropValue::F32(0.5),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 10,
            component_id: 501,
            kind: ComponentKind::Light,
            ts: next_ts(),
        })
        .is_success());

    // FormulaRoot + ReadComponentField(Slider) -> Mul(2.0) -> DriveField(Light.w, Ring 2)
    // + OnTimer -> SetVar -> StateVar + OnGrabStart / OnGrabEnd.
    assert!(store
        .apply(CrdtOp::SpawnNode {
            node: 100,
            parent: None,
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::AttachComponent {
            owner: 100,
            component_id: 1000,
            kind: ComponentKind::FormulaRoot,
            ts: next_ts(),
        })
        .is_success());

    for (eid, cid, op, vt) in [
        (
            101,
            1001,
            FormulaOp::ReadComponentField,
            FormulaValueType::F32,
        ),
        (102, 1002, FormulaOp::Const, FormulaValueType::F32),
        (103, 1003, FormulaOp::Mul, FormulaValueType::F32),
        (104, 1004, FormulaOp::DriveField, FormulaValueType::F32),
        (105, 1005, FormulaOp::OnTimer, FormulaValueType::F32),
        (106, 1006, FormulaOp::StateVar, FormulaValueType::Bool),
        (107, 1007, FormulaOp::Not, FormulaValueType::Bool),
        (108, 1008, FormulaOp::SetVar, FormulaValueType::Bool),
        (109, 1009, FormulaOp::OnGrabStart, FormulaValueType::Bool),
        (110, 1010, FormulaOp::OnGrabEnd, FormulaValueType::Bool),
        (111, 1011, FormulaOp::ElapsedTime, FormulaValueType::F32),
        (112, 1012, FormulaOp::DeltaTime, FormulaValueType::F32),
        (113, 1013, FormulaOp::Sin, FormulaValueType::F32),
        (114, 1014, FormulaOp::If, FormulaValueType::Bool),
        (119, 1019, FormulaOp::OnContactEnter, FormulaValueType::Bool),
        (120, 1020, FormulaOp::OnContactExit, FormulaValueType::Bool),
        (121, 1021, FormulaOp::OnGazeEnter, FormulaValueType::Bool),
        (122, 1022, FormulaOp::OnGazeExit, FormulaValueType::Bool),
        (115, 1015, FormulaOp::Sequence, FormulaValueType::Bool),
        (116, 1016, FormulaOp::Delay, FormulaValueType::F32),
        (117, 1017, FormulaOp::Display, FormulaValueType::F32),
        (118, 1018, FormulaOp::Const, FormulaValueType::F32),
    ] {
        assert!(store
            .apply(CrdtOp::SpawnNode {
                node: eid,
                parent: Some(100),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::AttachComponent {
                owner: eid,
                component_id: cid,
                kind: ComponentKind::FormulaNode,
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_OP,
                value: PropValue::U32(op as u32),
                ts: next_ts(),
            })
            .is_success());
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_VALUE_TYPE,
                value: PropValue::U32(vt as u32),
                ts: next_ts(),
            })
            .is_success());
    }

    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1001,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(500),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1001,
            prop_key: edit_field_id::FORMULA_NODE_SOURCE_FIELD_ID,
            value: PropValue::U32(edit_field_id::SLIDER_VALUE),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1002,
            prop_key: edit_field_id::FORMULA_NODE_CONST_F32X4,
            value: PropValue::F32x4([2.0, 0.0, 0.0, 0.0]),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1003,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1001),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1003,
            prop_key: edit_field_id::FORMULA_NODE_IN_B,
            value: PropValue::ComponentRef(1002),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1004,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1003),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1004,
            prop_key: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value: PropValue::ComponentRef(501),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1004,
            prop_key: edit_field_id::FORMULA_NODE_TARGET_FIELD_ID,
            value: PropValue::U32(edit_field_id::LIGHT_COLOR_RGBA),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1004,
            prop_key: edit_field_id::FORMULA_NODE_FIELD_CHANNEL,
            value: PropValue::U32(FormulaFieldChannel::W as u32),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1005,
            prop_key: edit_field_id::FORMULA_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.1, 0.0, 0.0, 0.0]),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1006,
            prop_key: edit_field_id::FORMULA_NODE_CONST_U32,
            value: PropValue::U32(0),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1007,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1006),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1008,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1007),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1008,
            prop_key: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value: PropValue::ComponentRef(1005),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1008,
            prop_key: edit_field_id::FORMULA_NODE_TARGET_COMPONENT,
            value: PropValue::ComponentRef(1006),
            ts: next_ts(),
        })
        .is_success());
    for cid in [1009, 1010] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
                value: PropValue::EntityRef(10),
                ts: next_ts(),
            })
            .is_success());
    }
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1013,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1011),
            ts: next_ts(),
        })
        .is_success());
    // s-1057: Wire OnTimer -> Sequence -> (slot 0: If -> Delay(0.05s), slot 1: noop) + Display(Sin).
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1015,
            prop_key: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value: PropValue::ComponentRef(1005),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1014,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1006),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1014,
            prop_key: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value: PropValue::ComponentRef(1015),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1018,
            prop_key: edit_field_id::FORMULA_NODE_CONST_F32X4,
            value: PropValue::F32x4([0.05, 0.0, 0.0, 0.0]),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1016,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1018),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1016,
            prop_key: edit_field_id::FORMULA_NODE_IMPULSE_IN,
            value: PropValue::ComponentRef(1014),
            ts: next_ts(),
        })
        .is_success());
    assert!(store
        .apply(CrdtOp::SetComponentProperty {
            component_id: 1017,
            prop_key: edit_field_id::FORMULA_NODE_IN_A,
            value: PropValue::ComponentRef(1013),
            ts: next_ts(),
        })
        .is_success());

    for cid in [1019u64, 1020, 1021, 1022] {
        assert!(store
            .apply(CrdtOp::SetComponentProperty {
                component_id: cid,
                prop_key: edit_field_id::FORMULA_NODE_SOURCE_ENTITY,
                value: PropValue::EntityRef(10),
                ts: next_ts(),
            })
            .is_success());
    }

    let mut kernel = DualAstKernel::new();
    let mut contact_targets = Vec::with_capacity(8);
    let mut gaze_targets = Vec::with_capacity(8);
    // Warmup tick compiles SoA IR and preallocates scratch buffers.
    kernel.collect_active_trigger_targets(&store, &mut contact_targets, &mut gaze_targets);
    assert_eq!(contact_targets, &[10]);
    assert_eq!(gaze_targets, &[10]);
    let warmup =
        kernel.step_split_with_triggers(&store, 1.0 / 60.0, FormulaTriggerInputs::default());
    assert_eq!(
        warmup.ring2,
        &[VolatileRing2Effect::SetLightIntensityOverride {
            component_id: 501,
            intensity: 1.0,
        }]
    );

    ALLOC_COUNT.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    let mut saw_true = false;
    for tick in 0..120 {
        kernel.collect_active_trigger_targets(&store, &mut contact_targets, &mut gaze_targets);
        let grabbed: &[u32] = if (tick / 15) % 2 == 0 { &[10] } else { &[] };
        let contacted: &[u32] = if (tick / 10) % 2 == 0 { &[10] } else { &[] };
        let gazed: &[u32] = if (tick / 12) % 2 == 0 { &[10] } else { &[] };
        let out = kernel.step_split_with_triggers(
            &store,
            1.0 / 60.0,
            FormulaTriggerInputs {
                grabbed_entities: grabbed,
                contacted_entities: contacted,
                gazed_entities: gazed,
            },
        );
        assert!(out.ring1.is_empty());
        assert_eq!(out.ring2.len(), 1);
        if kernel.formula_node_state(1006).and_then(|s| s.value)
            == Some(alchemy_shared_sim::FormulaValue::Bool(true))
        {
            saw_true = true;
        }
    }
    COUNTING.store(false, Ordering::SeqCst);

    assert!(
        saw_true,
        "OnTimer -> SetVar -> StateVar impulse path must actually fire during the 120-tick steady loop"
    );
    assert_eq!(
        ALLOC_COUNT.load(Ordering::SeqCst),
        0,
        "steady 60Hz Formula ticks must perform zero heap allocations"
    );
}
