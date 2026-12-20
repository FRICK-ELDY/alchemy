use super::*;
use crate::spatial_lens::extract::{InspectorScalarScrub, SoftLeaseChrome};
use crate::spatial_lens::laser::LaserCursorKind;
use crate::spatial_lens::prim::{pack_panel_kind, GpuPanelHeader, GpuUiPrim, UiPrimKind};

#[test]
fn append_rebased_panels_offsets_headers_and_prim_panel_indices() {
    let mut dst_headers = vec![GpuPanelHeader {
        prim_start_index: 0,
        prim_count: 2,
        ..Default::default()
    }];
    let mut dst_prims = vec![
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(0, UiPrimKind::RoundedBox, 0),
            ..Default::default()
        },
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(0, UiPrimKind::MsdfGlyph, 3),
            ..Default::default()
        },
    ];

    let src_headers = vec![
        GpuPanelHeader {
            prim_start_index: 0,
            prim_count: 1,
            ..Default::default()
        },
        GpuPanelHeader {
            prim_start_index: 1,
            prim_count: 1,
            ..Default::default()
        },
    ];
    let src_prims = vec![
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(0, UiPrimKind::FlatRect, 5),
            binding_id: 101,
            ..Default::default()
        },
        GpuUiPrim {
            panel_and_kind: pack_panel_kind(1, UiPrimKind::MsdfGlyph, 7),
            binding_id: 202,
            ..Default::default()
        },
    ];

    append_rebased_panels(&src_headers, &src_prims, &mut dst_headers, &mut dst_prims);

    assert_eq!(dst_headers.len(), 3);
    assert_eq!(dst_headers[1].prim_start_index, 2);
    assert_eq!(dst_headers[2].prim_start_index, 3);
    assert_eq!(dst_prims.len(), 4);
    assert_eq!(
        dst_prims[2].panel_and_kind,
        pack_panel_kind(1, UiPrimKind::FlatRect, 5)
    );
    assert_eq!(
        dst_prims[3].panel_and_kind,
        pack_panel_kind(2, UiPrimKind::MsdfGlyph, 7)
    );
    assert_eq!(dst_prims[2].binding_id, 101);
    assert_eq!(dst_prims[3].binding_id, 202);
}

#[test]
fn append_rebased_panels_rejects_out_of_range_panel_index_atomically() {
    let mut dst_headers = vec![GpuPanelHeader::default()];
    let mut dst_prims = vec![GpuUiPrim::default()];
    let src_headers = vec![GpuPanelHeader {
        prim_start_index: 0,
        prim_count: 1,
        ..Default::default()
    }];
    let bad_prims = vec![GpuUiPrim {
        panel_and_kind: pack_panel_kind(2, UiPrimKind::FlatRect, 0),
        ..Default::default()
    }];
    append_rebased_panels(&src_headers, &bad_prims, &mut dst_headers, &mut dst_prims);
    assert_eq!(dst_headers.len(), 1);
    assert_eq!(dst_prims.len(), 1);
}

#[test]
fn cursor_kind_tracks_binding_and_scrub_states() {
    let mut ctrl = SpatialLensController::new();
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Default);

    ctrl.state.hovered_binding = 1;
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Interaction);

    ctrl.state.scalar_scrub = Some(InspectorScalarScrub {
        field_binding: 99,
        start_u: 10.0,
        base_value: 1.0,
    });
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Slider);

    ctrl.state.soft_lease = Some(SoftLeaseChrome {
        holder_actor_id: 77,
        is_mine: false,
    });
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::PeerLocked);

    ctrl.state.soft_lease = Some(SoftLeaseChrome {
        holder_actor_id: 10,
        is_mine: true,
    });
    assert_eq!(ctrl.cursor_kind(), LaserCursorKind::Slider);
}
