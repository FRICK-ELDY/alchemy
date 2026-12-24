//! Widget-to-UIX binding & local `SceneStore` CRDT emit helpers for Dash UIX layers (`s-1120`).
//!
//! Guarantees:
//! - Maps every Dash interactive text input `WidgetId` to its `TextField` binding, explicitly
//!   marking password fields (`HomeFieldPassword`, `HomeFieldPasswordConfirm`) as secret so
//!   `TEXT_FIELD_IS_PASSWORD` is set and IME preedit is never attached (P0-1).
//! - Identifies full-canvas modal backdrop widgets so `UixLayerHost` emits `ModalOverlay`
//!   entities and attaches subsequent modal widgets as children.
//! - Provides zero-panic local `SceneStore` CRDT emission helpers (`spawn_node`, `attach_comp`,
//!   `set_prop`, `attach_rect`).
//!
//! Non-guarantees:
//! - Layout calculation or hit-testing (owned by `UixLayerHost` and `world_ui::UixEngine`).

use alchemy_protocol::edit_field_id;
use alchemy_shared_sim::{
    ComponentId, ComponentKind, CrdtOp, EntityId, OpTimestamp, PropValue, SceneStore,
};

use super::super::super::layout::WidgetId;
use super::super::{CustomEndpointField, DashState, HomeField, DEFAULT_SESSION_NAME};

pub(super) struct TextFieldBinding<'a> {
    pub(super) text: &'a str,
    pub(super) placeholder: &'a str,
    pub(super) is_focused: bool,
    pub(super) is_password: bool,
}

pub(super) fn text_field_binding<'a>(
    state: &'a DashState,
    widget: WidgetId,
) -> Option<TextFieldBinding<'a>> {
    let binding = match widget {
        WidgetId::HomeFieldIdentifier => TextFieldBinding {
            text: state.connection.home_identifier.as_str(),
            placeholder: "username / email",
            is_focused: state.connection.home_focus == Some(HomeField::Identifier),
            is_password: false,
        },
        // P0-1: never copy plaintext password bytes into `SceneStore` (visual masking is owned
        // by `DashLayer` and `TEXT_FIELD_IS_PASSWORD` enforces secret semantics in `UixEngine`).
        WidgetId::HomeFieldPassword => TextFieldBinding {
            text: "",
            placeholder: "password",
            is_focused: state.connection.home_focus == Some(HomeField::Password),
            is_password: true,
        },
        WidgetId::HomeFieldPasswordConfirm => TextFieldBinding {
            text: "",
            placeholder: "confirm password",
            is_focused: state.connection.home_focus == Some(HomeField::PasswordConfirm),
            is_password: true,
        },
        WidgetId::HomeFieldUsername => TextFieldBinding {
            text: state.connection.home_username.as_str(),
            placeholder: "username",
            is_focused: state.connection.home_focus == Some(HomeField::Username),
            is_password: false,
        },
        WidgetId::HomeFieldEmail => TextFieldBinding {
            text: state.connection.home_email.as_str(),
            placeholder: "email",
            is_focused: state.connection.home_focus == Some(HomeField::Email),
            is_password: false,
        },
        WidgetId::HomeFieldBirthday => TextFieldBinding {
            text: state.connection.home_birthday.as_str(),
            placeholder: "YYYY-MM-DD",
            is_focused: state.connection.home_focus == Some(HomeField::Birthday),
            is_password: false,
        },
        WidgetId::HomeCreateName => TextFieldBinding {
            text: state.room.home_session_name.as_str(),
            placeholder: DEFAULT_SESSION_NAME,
            is_focused: state.connection.home_focus == Some(HomeField::SessionName),
            is_password: false,
        },
        WidgetId::SettingsRoomId => TextFieldBinding {
            text: state.room.home_room_id.as_str(),
            placeholder: "room-id",
            is_focused: state.connection.home_focus == Some(HomeField::RoomId),
            is_password: false,
        },
        WidgetId::RoomKickSubField => TextFieldBinding {
            text: state.room_kick_sub.as_str(),
            placeholder: "target sub (click + type)",
            is_focused: state.connection.home_focus == Some(HomeField::KickSub),
            is_password: false,
        },
        WidgetId::InventoryVcsBranchField => TextFieldBinding {
            text: state.inventory_vcs.branch.as_str(),
            placeholder: "main",
            is_focused: state.connection.home_focus == Some(HomeField::VcsBranch),
            is_password: false,
        },
        WidgetId::InventoryVcsMessageField => TextFieldBinding {
            text: state.inventory_vcs.message.as_str(),
            placeholder: "commit message",
            is_focused: state.connection.home_focus == Some(HomeField::VcsMessage),
            is_password: false,
        },
        WidgetId::OperatorCustomHost | WidgetId::SettingsConnHost => TextFieldBinding {
            text: state.connection.custom_host.as_str(),
            placeholder: "host",
            is_focused: state.connection.custom_host_focus,
            is_password: false,
        },
        WidgetId::OperatorCustomAuth | WidgetId::SettingsConnAuth => TextFieldBinding {
            text: state.connection.custom_auth_url.as_str(),
            placeholder: "auth url",
            is_focused: state.connection.custom_endpoint_focus == Some(CustomEndpointField::Auth),
            is_password: false,
        },
        WidgetId::OperatorCustomWorld | WidgetId::SettingsConnWorld => TextFieldBinding {
            text: state.connection.custom_world_url.as_str(),
            placeholder: "world url",
            is_focused: state.connection.custom_endpoint_focus == Some(CustomEndpointField::World),
            is_password: false,
        },
        WidgetId::OperatorCustomAssets | WidgetId::SettingsConnAssets => TextFieldBinding {
            text: state.connection.custom_assets_url.as_str(),
            placeholder: "assets url",
            is_focused: state.connection.custom_endpoint_focus == Some(CustomEndpointField::Assets),
            is_password: false,
        },
        WidgetId::OperatorCustomRelay | WidgetId::SettingsConnRelay => TextFieldBinding {
            text: state.connection.custom_zenoh_connect.as_str(),
            placeholder: "relay endpoint",
            is_focused: state.connection.custom_endpoint_focus == Some(CustomEndpointField::Relay),
            is_password: false,
        },
        _ => return None,
    };
    Some(binding)
}

#[inline]
pub(super) const fn is_full_canvas_modal_backdrop(widget: WidgetId) -> bool {
    matches!(
        widget,
        WidgetId::SessionEnterBlocker
            | WidgetId::GatewayPrefsBackdrop
            | WidgetId::MicModeMenuDismiss
            | WidgetId::FederationVisitBlocker
    )
}

#[inline]
pub(super) fn alloc_cid(next_cid: &mut ComponentId) -> ComponentId {
    let id = *next_cid;
    *next_cid = next_cid.saturating_add(1);
    id
}

#[inline]
fn next_ts(lamport: &mut u64) -> OpTimestamp {
    let l = *lamport;
    *lamport = lamport.saturating_add(1);
    OpTimestamp::new(l, 1)
}

pub(super) fn spawn_node(
    store: &mut SceneStore,
    id: EntityId,
    parent: Option<EntityId>,
    lamport: &mut u64,
) {
    let _ = store.apply_sparse(CrdtOp::SpawnNode {
        ts: next_ts(lamport),
        node: id,
        parent,
    });
}

pub(super) fn attach_comp(
    store: &mut SceneStore,
    cid: ComponentId,
    owner: EntityId,
    kind: ComponentKind,
    lamport: &mut u64,
) {
    let _ = store.apply_sparse(CrdtOp::AttachComponent {
        ts: next_ts(lamport),
        component_id: cid,
        owner,
        kind,
    });
}

pub(super) fn set_prop(
    store: &mut SceneStore,
    cid: ComponentId,
    prop_key: u32,
    value: PropValue,
    lamport: &mut u64,
) {
    let _ = store.apply_sparse(CrdtOp::SetComponentProperty {
        ts: next_ts(lamport),
        component_id: cid,
        prop_key,
        value,
    });
}

pub(super) fn attach_rect(
    store: &mut SceneStore,
    owner: EntityId,
    rect: [f32; 4],
    next_cid: &mut ComponentId,
    lamport: &mut u64,
) {
    let rcid = alloc_cid(next_cid);
    attach_comp(store, rcid, owner, ComponentKind::RectTransform, lamport);
    set_prop(
        store,
        rcid,
        edit_field_id::UI_RECT_ANCHORS,
        PropValue::F32x4([0.0, 0.0, 0.0, 0.0]),
        lamport,
    );
    set_prop(
        store,
        rcid,
        edit_field_id::UI_RECT_OFFSETS,
        PropValue::F32x4([rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]]),
        lamport,
    );
}
