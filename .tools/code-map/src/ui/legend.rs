//! キャンバス右下の凡例オーバーレイ。
//!
//! 保証: 凡例の色はノード描画と同じ `accent_color` と矢印色の定数から取り、実物とずれない。
//! 非保証: 凡例は固定文言で、表示対象（ユニット／ファイル）の件数は示さない。

use super::canvas::{INCOMING_COLOR, OUTGOING_COLOR, accent_color};
use crate::model::{Lang, UnitKind};
use crate::view::NodeKind;
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Stroke, StrokeKind, Vec2,
};

/// キャンバス右下に凡例を描く。`canvas_rect` は描画領域全体。
pub(super) fn draw_legend(painter: &egui::Painter, canvas_rect: Rect) {
    // 色はノードの描画と同じ `accent_color` から取り、凡例と実物がずれないようにする。
    let items: &[(&str, Option<Color32>)] = &[
        (
            "Rust クレート（ユニット）",
            Some(accent_color(NodeKind::Unit(UnitKind::Crate), false)),
        ),
        (
            "Elixir アプリ（ユニット）",
            Some(accent_color(NodeKind::Unit(UnitKind::MixApp), false)),
        ),
        (
            ".rs ファイル",
            Some(accent_color(NodeKind::File(Lang::Rust), false)),
        ),
        (
            ".ex / .exs ファイル",
            Some(accent_color(NodeKind::File(Lang::Elixir), false)),
        ),
        (
            ".proto ファイル",
            Some(accent_color(NodeKind::File(Lang::Proto), false)),
        ),
        ("依存先 (使う →)", Some(OUTGOING_COLOR)),
        ("依存元 (使われる ←)", Some(INCOMING_COLOR)),
        ("枠: 橙=git変更 緑=新規 紫=循環", None),
        ("右上バッジ: 500+ = 500行超", None),
    ];
    let row = 18.0;
    let w = 280.0;
    let h = 24.0 + items.len() as f32 * row;
    let rect = Rect::from_min_size(
        Pos2::new(
            canvas_rect.right() - w - 12.0,
            canvas_rect.bottom() - h - 12.0,
        ),
        Vec2::new(w, h),
    );
    painter.rect_filled(
        rect,
        CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(18, 20, 26, 215),
    );
    painter.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(1.0, Color32::from_gray(70)),
        StrokeKind::Inside,
    );

    let font = FontId::proportional(11.0);
    for (idx, (label, color)) in items.iter().enumerate() {
        let y = rect.min.y + 12.0 + idx as f32 * row;
        let text_x = match color {
            Some(color) => {
                painter.circle_filled(Pos2::new(rect.min.x + 14.0, y + 5.0), 4.0, *color);
                26.0
            }
            None => 14.0,
        };
        painter.text(
            Pos2::new(rect.min.x + text_x, y),
            Align2::LEFT_TOP,
            *label,
            font.clone(),
            Color32::from_gray(215),
        );
    }
}
