//! Voice panel and report-dialog clicks (x0152 / x0154).
//!
//! Each handler returns `None` (without side effects) when `hit` is not one of its widgets, so the
//! dispatcher in `click` can try handlers in order. Exhaustiveness over `WidgetId` is not
//! compiler-checked here: an unhandled id is a no-op click.

use super::super::*;

impl SystemUi {
    pub(super) fn click_voice_report(&mut self, hit: WidgetId) -> Option<UiAction> {
        Some(match hit {
            // Microphone: chrome icon (either state) and the Voice panel button.
            WidgetId::Mic | WidgetId::MicOff | WidgetId::VoiceMicToggle => {
                if !self.state.room_tab_allowed() {
                    // The mic only exists inside a room (a new voice bus starts muted anyway).
                    self.state.worlds_status = "Join a room to use the microphone".into();
                    self.state.home_status = "Join a room to use the microphone".into();
                    self.mark_dash_form_dirty();
                    self.rebuild();
                    return Some(UiAction::None);
                }
                UiAction::Voice(VoiceUiOp::ToggleMic)
            }
            WidgetId::VoiceShieldToggle => UiAction::Voice(VoiceUiOp::ToggleShield),
            WidgetId::VoiceVolumeDec => {
                UiAction::Voice(VoiceUiOp::VolumeStep(-voice_ui::VOLUME_STEP_PCT))
            }
            WidgetId::VoiceVolumeInc => {
                UiAction::Voice(VoiceUiOp::VolumeStep(voice_ui::VOLUME_STEP_PCT))
            }
            WidgetId::VoiceMuteSelected if self.state.voice_selected.is_some() => {
                UiAction::Voice(VoiceUiOp::ToggleMuteSelected)
            }
            WidgetId::VoiceBlockSelected if self.state.voice_selected.is_some() => {
                UiAction::Voice(VoiceUiOp::ToggleBlockSelected)
            }
            WidgetId::VoiceMuteSelected | WidgetId::VoiceBlockSelected => UiAction::None,
            WidgetId::VoicePeerRow0
            | WidgetId::VoicePeerRow1
            | WidgetId::VoicePeerRow2
            | WidgetId::VoicePeerRow3
            | WidgetId::VoicePeerRow4
            | WidgetId::VoicePeerRow5 => {
                let picked = dash::voice_peer_row_index(hit)
                    .and_then(|i| self.state.voice.peers.get(i))
                    .map(|p| p.sub.clone());
                if let Some(sub) = picked {
                    // Clicking the selected row again clears the selection.
                    self.state.voice_selected =
                        if self.state.voice_selected.as_deref() == Some(sub.as_str()) {
                            None
                        } else {
                            Some(sub)
                        };
                    self.rebuild();
                }
                UiAction::None
            }
            // x0154 report dialog. The Send hit only exists on Confirm / a retryable failure
            // (see `dash::report`), and `ReportFlow` refuses it in any other step as well.
            WidgetId::VoiceReportOpen => UiAction::Report(ReportOp::OpenSelected),
            WidgetId::SettingsReportOpen => UiAction::Report(ReportOp::OpenPicker),
            WidgetId::ReportReason0
            | WidgetId::ReportReason1
            | WidgetId::ReportReason2
            | WidgetId::ReportReason3 => dash::report_reason_index(hit)
                .map_or(UiAction::None, |i| UiAction::Report(ReportOp::Reason(i))),
            WidgetId::ReportPick0
            | WidgetId::ReportPick1
            | WidgetId::ReportPick2
            | WidgetId::ReportPick3
            | WidgetId::ReportPick4
            | WidgetId::ReportPick5 => dash::report_pick_index(hit)
                .map_or(UiAction::None, |i| UiAction::Report(ReportOp::Pick(i))),
            WidgetId::ReportPagePrev => UiAction::Report(ReportOp::PagePrev),
            WidgetId::ReportPageNext => UiAction::Report(ReportOp::PageNext),
            WidgetId::ReportToggleTarget => UiAction::Report(ReportOp::ToggleTarget),
            WidgetId::ReportToggleOwn => UiAction::Report(ReportOp::ToggleOwn),
            WidgetId::ReportReview => UiAction::Report(ReportOp::Review),
            WidgetId::ReportBack => UiAction::Report(ReportOp::Back),
            WidgetId::ReportSend => UiAction::Report(ReportOp::Send),
            WidgetId::ReportClose => UiAction::Report(ReportOp::Close),
            WidgetId::ReportKeepLeave => UiAction::ReportKeepAndLeave,
            WidgetId::ReportDiscardDraft => UiAction::Report(ReportOp::DiscardDraft),
            _ => return None,
        })
    }
}
