//! Step1 connection list / Federation stub / MainHub (Participation | Organizing) views.

pub(super) mod catalog_preview;
mod federation;
pub(super) mod home_copy;
mod main_hub;
mod organizing;
mod step1;
mod welcome;

pub(super) use self::catalog_preview::{
    ORGANIZING_ROW_GAP, ORGANIZING_ROW_H, PUBLIC_ROW_GAP, PUBLIC_ROW_H,
};
pub(crate) use self::federation::build_federation_stub_view;
pub(super) use self::federation::{FED_SECTION_GAP, FED_SECTION_H};
pub(crate) use self::home_copy::active_resume_room;
pub(super) use self::home_copy::RESUME_CARD_BLOCK_H;
pub(crate) use self::main_hub::build_main_hub_view;
pub(super) use self::organizing::{organizing_shows_rows, ORGANIZING_STATE_CARD_H};
pub(crate) use self::step1::{
    build_step1_operator_view, step1_recent_slot_base, step1_scroll_content_height,
    step1_scroll_viewport_rect,
};
