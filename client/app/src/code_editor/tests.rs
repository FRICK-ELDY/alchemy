//! Unit tests for the shared Formula / Shader Pure-Rust code editor foundation (s-1061).

use alchemy_shared_sim::MAX_DSL_TEXT_BYTES;

use super::buffer::CodeBuffer;
use super::highlight::{CodeLanguage, TokenKind};
use super::input::{CodeDiagnostic, CodeEditorKey, CodeEditorModifiers, CodeEditorState};
use super::layout::{push_code_editor_view, CodeEditorBindings, CodeEditorLayoutParams};
use crate::system_ui::paint::{AdaptedLayout, AdaptedViewBuilder};

#[test]
fn buffer_editing_newline_delete_caret_selection_and_undo_redo() {
    let mut buf = CodeBuffer::new();
    assert!(buf.insert_text("var x: f32 = 1.0;"));
    assert!(buf.insert_newline());
    assert!(buf.insert_text("let y: f32 = x + 2.0;"));
    assert_eq!(buf.line_count(), 2);
    assert_eq!(buf.caret_line_col(), (1, 21));

    // Home + Shift+Right x3 selects "let"
    buf.move_line_start(false);
    assert_eq!(buf.caret_line_col(), (1, 0));
    for _ in 0..3 {
        buf.move_right(true);
    }
    assert_eq!(buf.selected_text(), Some("let"));

    // Replace selection with "var"
    assert!(buf.insert_text("var"));
    assert_eq!(buf.line_str(1), "var y: f32 = x + 2.0;");

    // Delete forward and Backspace
    buf.move_line_start(false);
    assert!(buf.delete());
    assert_eq!(buf.line_str(1), "ar y: f32 = x + 2.0;");
    assert!(buf.undo());
    assert_eq!(buf.line_str(1), "var y: f32 = x + 2.0;");
    assert!(buf.redo());
    assert_eq!(buf.line_str(1), "ar y: f32 = x + 2.0;");
    assert!(buf.undo());
    assert!(buf.undo());
    assert_eq!(buf.line_str(1), "let y: f32 = x + 2.0;");

    // Select all + backspace clears buffer cleanly
    buf.select_all();
    assert!(buf.backspace());
    assert_eq!(buf.text(), "");
    assert_eq!(buf.caret_line_col(), (0, 0));
}

#[test]
fn buffer_utf8_boundary_safety_and_clipboard_paste_normalization() {
    let mut buf = CodeBuffer::new();
    assert!(buf.paste("// 日本語コメント\r\nvar 速度: f32 = 3.5;\rlet 結果 = 速度;"));
    assert_eq!(buf.line_count(), 3);
    assert_eq!(buf.line_str(0), "// 日本語コメント");
    assert_eq!(buf.line_str(1), "var 速度: f32 = 3.5;");
    assert_eq!(buf.line_str(2), "let 結果 = 速度;");

    // Navigate across multi-byte UTF-8 characters without panic
    buf.set_caret_line_col(1, 5, false);
    assert_eq!(buf.caret_line_col(), (1, 5));
    buf.move_left(true);
    assert_eq!(buf.selected_text(), Some("速"));
    assert!(buf.backspace());
    assert_eq!(buf.line_str(1), "var 度: f32 = 3.5;");
    assert!(buf.undo());
    assert_eq!(buf.line_str(1), "var 速度: f32 = 3.5;");
}

#[test]
fn buffer_enforces_max_dsl_text_bytes_fail_closed() {
    let mut buf = CodeBuffer::new();
    let seed = "var a: f32 = 1.0;\n";
    assert!(buf.set_text(seed));
    let rev_before = buf.revision();

    // Oversized paste is rejected fail-closed without mutating buffer or revision
    let oversized = "x".repeat(MAX_DSL_TEXT_BYTES + 1);
    assert!(!buf.paste(&oversized));
    assert_eq!(buf.text(), seed);
    assert_eq!(buf.revision(), rev_before);

    // Insertion that crosses MAX_DSL_TEXT_BYTES is also rejected fail-closed
    let exact_remainder = "a".repeat(MAX_DSL_TEXT_BYTES - seed.len());
    assert!(buf.insert_text(&exact_remainder));
    assert_eq!(buf.text().len(), MAX_DSL_TEXT_BYTES);
    let rev_full = buf.revision();
    assert!(!buf.insert_text("!"));
    assert!(!buf.insert_newline());
    assert_eq!(buf.text().len(), MAX_DSL_TEXT_BYTES);
    assert_eq!(buf.revision(), rev_full);
}

#[test]
fn highlighter_switches_between_formula_and_shader_and_reuses_cache_on_steady_frames() {
    let mut editor = CodeEditorState::new(CodeLanguage::Formula);
    let src = "\
// Formula sample
var gain: f32 = 1.5;
let out: f32 = sin(ElapsedTime) * gain;
";
    assert!(editor.buffer.set_text(src));

    // Initial sync tokenizes all lines
    assert!(editor.sync_highlight_cache());
    assert_eq!(editor.highlight_cache.rebuild_count(), 1);
    let first_tokenized = editor.highlight_cache.tokenized_lines_total();
    assert!(first_tokenized >= 3);

    // Steady-state frame: unchanged buffer skips re-tokenization completely
    assert!(!editor.sync_highlight_cache());
    assert!(!editor.sync_highlight_cache());
    assert_eq!(editor.highlight_cache.rebuild_count(), 1);
    assert_eq!(
        editor.highlight_cache.tokenized_lines_total(),
        first_tokenized
    );

    // Verify Formula token kinds
    let line0 = &editor.highlight_cache.lines()[0];
    assert_eq!(line0.spans[0].kind, TokenKind::Comment);
    let line1 = &editor.highlight_cache.lines()[1];
    assert!(line1
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Keyword && s.text.as_ref() == "var"));
    assert!(line1
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Type && s.text.as_ref() == "f32"));
    assert!(line1
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Number && s.text.as_ref() == "1.5"));
    let line2 = &editor.highlight_cache.lines()[2];
    assert!(line2
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::FunctionOrNode && s.text.as_ref() == "sin"));

    // Single-line edit re-tokenizes only that dirty line
    editor.begin_edit(false);
    editor.buffer.set_caret_line_col(1, 19, false);
    assert!(editor.on_text_input("0", false));
    assert!(editor.sync_highlight_cache());
    assert_eq!(editor.highlight_cache.rebuild_count(), 2);
    assert_eq!(
        editor.highlight_cache.tokenized_lines_total(),
        first_tokenized + 1,
        "only the single mutated line should be re-tokenized"
    );

    // Switching to Shader language re-tokenizes with Shader DSL keywords/types/builtins
    editor.set_language(CodeLanguage::Shader);
    assert!(editor.set_text(
        "param tint: vec4 = vec4(1.0, 1.0, 1.0, 1.0);\ntex main_tex = comp(10);\nlet c: color = sample_tex2d(main_tex, uv0());\nsurface { albedo: c, }"
    ));
    assert!(editor.sync_highlight_cache());
    let s0 = &editor.highlight_cache.lines()[0];
    assert!(s0
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Keyword && s.text.as_ref() == "param"));
    assert!(s0
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Type && s.text.as_ref() == "vec4"));
    let s1 = &editor.highlight_cache.lines()[1];
    assert!(s1
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Keyword && s.text.as_ref() == "tex"));
    let s2 = &editor.highlight_cache.lines()[2];
    assert!(s2
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Type && s.text.as_ref() == "color"));
    assert!(s2
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::FunctionOrNode && s.text.as_ref() == "sample_tex2d"));
    let s3 = &editor.highlight_cache.lines()[3];
    assert!(s3
        .spans
        .iter()
        .any(|s| s.kind == TokenKind::Keyword && s.text.as_ref() == "surface"));
}

#[test]
fn vertical_horizontal_scroll_and_diagnostic_click_jump() {
    let mut editor = CodeEditorState::new(CodeLanguage::Formula);
    let mut text = String::new();
    for i in 1..=25 {
        text.push_str(&format!(
            "var long_variable_name_number_{i:02}: f32 = {i}.0 + 100.0 + 200.0;\n"
        ));
    }
    assert!(editor.buffer.set_text(&text));
    editor.viewport.visible_lines = 8;
    editor.viewport.visible_cols = 20;
    editor.viewport.scroll_line = 0;
    editor.viewport.scroll_col = 0;

    // Vertical & horizontal scrolling clamps cleanly
    editor.on_scroll(5, 10);
    assert_eq!(editor.viewport.scroll_line, 5);
    assert_eq!(editor.viewport.scroll_col, 10);
    editor.on_scroll(-100, -100);
    assert_eq!(editor.viewport.scroll_line, 0);
    assert_eq!(editor.viewport.scroll_col, 0);

    // Click diagnostic on line 18, column 32 -> caret jumps and viewport scrolls automatically
    editor.set_diagnostics(vec![CodeDiagnostic {
        line: 18,
        column: 32,
        message: "expected expression".to_owned(),
    }]);
    assert!(editor.jump_to_diagnostic(0, false));
    assert_eq!(editor.buffer.caret_line_col(), (17, 31));
    assert!(editor.viewport.scroll_line > 0);
    assert!(editor.viewport.scroll_col > 0);
    assert!(editor.editing);

    // Read-only diagnostic jump still scrolls and moves caret, but does not enable editing
    editor.end_edit();
    assert!(editor.jump_to_diagnostic(0, true));
    assert!(!editor.editing);
}

#[test]
fn layout_emission_skips_cache_rebuild_on_steady_frame_and_read_only_blocks_keys() {
    let mut editor = CodeEditorState::new(CodeLanguage::Formula);
    assert!(editor
        .buffer
        .set_text("var a: f32 = 1.0;\nvar b: f32 = 2.0;\n"));
    editor.push_diagnostic(2, 5, "sample error");

    let mut out = AdaptedLayout::default();
    let params = CodeEditorLayoutParams {
        x: 10.0,
        y: 20.0,
        width: 360.0,
        visible_lines: 10,
        clip_top: 0.0,
        clip_bottom: 600.0,
        hovered_binding: 0,
        border: 0xffff_ffff,
        read_only: false,
    };
    let bindings = CodeEditorBindings {
        focus_binding: 100,
        scroll_up_binding: 101,
        scroll_down_binding: 102,
        scroll_left_binding: 103,
        scroll_right_binding: 104,
        diag_binding: |idx| 200 + idx as u32,
        trigger_completion_binding: 105,
        completion_binding: |idx| 300 + idx as u32,
        template_binding: |idx| 400 + idx as u32,
    };

    {
        let mut view = AdaptedViewBuilder::new(&mut out);
        let next_y = push_code_editor_view(&mut view, &mut editor, params, bindings);
        assert!(next_y > params.y);
    }
    assert_eq!(editor.highlight_cache.rebuild_count(), 1);

    // Second frame with no buffer mutation reuses highlight cache cleanly
    out.clear();
    {
        let mut view = AdaptedViewBuilder::new(&mut out);
        let _ = push_code_editor_view(&mut view, &mut editor, params, bindings);
    }
    assert_eq!(editor.highlight_cache.rebuild_count(), 1);

    // Read-only key / paste mutations fail closed
    editor.begin_edit(false);
    let snapshot = editor.text().to_owned();
    assert!(!editor.on_key(
        CodeEditorKey::Backspace,
        CodeEditorModifiers::default(),
        true
    ));
    assert!(!editor.on_key(CodeEditorKey::Enter, CodeEditorModifiers::default(), true));
    assert!(!editor.on_paste("extra", true));
    assert_eq!(editor.text(), snapshot);
}

#[test]
fn completion_popup_open_filter_navigate_confirm_cancel_and_read_only() {
    let mut editor = CodeEditorState::new(CodeLanguage::Formula);
    editor.begin_edit(false);
    assert!(editor.on_text_input("let y: f32 = sm", false));

    // Read-only trigger fails closed
    assert!(!editor.trigger_completion(true));
    assert!(!editor.completion.open);

    // Open at caret prefix "sm" -> smoothstep is first candidate
    assert!(editor.trigger_completion(false));
    assert!(editor.completion.open);
    assert_eq!(editor.completion.prefix, "sm");
    assert_eq!(editor.completion.candidates[0].label, "smoothstep");

    // Cancel closes popup without altering text or dropping edit focus
    assert!(!editor.on_key(CodeEditorKey::Escape, CodeEditorModifiers::default(), false));
    assert!(!editor.completion.open);
    assert!(editor.editing);
    assert_eq!(editor.text(), "let y: f32 = sm");

    // Re-open via TriggerCompletion key, confirm with Tab -> replaces "sm" with "smoothstep(edge0, edge1, x)"
    assert!(!editor.on_key(
        CodeEditorKey::TriggerCompletion,
        CodeEditorModifiers::default(),
        false
    ));
    assert!(editor.completion.open);
    assert!(editor.on_key(CodeEditorKey::Tab, CodeEditorModifiers::default(), false));
    assert!(!editor.completion.open);
    assert_eq!(editor.text(), "let y: f32 = smoothstep(edge0, edge1, x)");

    // Filter live while typing and navigate with Down/Up
    assert!(editor.on_text_input(";\nlet t: f32 = d", false));
    assert!(editor.trigger_completion(false));
    assert!(editor.completion.candidates.len() >= 2);
    let initial_selected = editor.completion.selected;
    assert!(!editor.on_key(CodeEditorKey::Down, CodeEditorModifiers::default(), false));
    assert_eq!(editor.completion.selected, initial_selected + 1);
    assert!(!editor.on_key(CodeEditorKey::Up, CodeEditorModifiers::default(), false));
    assert_eq!(editor.completion.selected, initial_selected);

    // Typing more characters narrows prefix dynamically ("del" -> delay / delta_time)
    assert!(editor.on_text_input("el", false));
    assert!(editor.completion.open);
    assert_eq!(editor.completion.prefix, "del");
    assert!(editor
        .completion
        .candidates
        .iter()
        .any(|c| c.label == "delay"));
    assert!(editor
        .completion
        .candidates
        .iter()
        .any(|c| c.label == "delta_time"));

    // Shader language queries NodeDomain::Shader catalog (s-1063)
    let mut shader_editor = CodeEditorState::new(CodeLanguage::Shader);
    shader_editor.begin_edit(false);
    assert!(shader_editor.on_text_input("let r: Float = toon", false));
    assert!(shader_editor.trigger_completion(false));
    assert!(shader_editor.completion.open);
    assert!(shader_editor
        .completion
        .candidates
        .iter()
        .any(|c| c.label == "toon_ramp"));
    assert!(shader_editor.confirm_completion(false));
    assert!(shader_editor.text().contains("toon_ramp("));
    let mut shader_tpl_editor = CodeEditorState::new(CodeLanguage::Shader);
    assert!(shader_tpl_editor.insert_template("shader.template.liltoon", false));
    assert!(shader_tpl_editor.text().contains("toon_ramp"));
    assert!(alchemy_shared_sim::parse_shader_dsl(shader_tpl_editor.text()).is_ok());
}

#[test]
fn template_insertion_populates_valid_formula_dsl_and_respects_read_only() {
    let mut editor = CodeEditorState::new(CodeLanguage::Formula);
    assert!(!editor.insert_template("formula.template.delayed_action", true));
    assert!(editor.text().is_empty());

    assert!(!editor.insert_template("formula.template.nonexistent", false));
    assert!(editor.insert_template("formula.template.delayed_action", false));
    assert!(editor.text().contains("delay(1.0)"));
    assert!(editor.text().contains("sequence"));
    assert!(alchemy_shared_sim::parse_formula_dsl(editor.text()).is_ok());

    // Index-based insertion (used by UI template bar) also works and supports Undo
    let mut editor2 = CodeEditorState::new(CodeLanguage::Formula);
    assert!(editor2.insert_template_by_index(0, false));
    assert!(alchemy_shared_sim::parse_formula_dsl(editor2.text()).is_ok());
    assert!(editor2.on_key(CodeEditorKey::Undo, CodeEditorModifiers::default(), false));
    assert!(editor2.text().is_empty());

    // Mid-line caret appends template cleanly at EOF without splitting existing statements
    editor2.reset_from_snapshot("var a: f32 = 1.0;");
    editor2.begin_edit(false);
    let _ = editor2.on_key(CodeEditorKey::Home, CodeEditorModifiers::default(), false);
    assert!(editor2.insert_template("formula.template.toggle", false));
    assert!(editor2.text().starts_with("var a: f32 = 1.0;\n"));

    // Multibyte UTF-8 immediately preceding identifier prefix remains char-boundary safe
    editor2.reset_from_snapshot("// 日本語 sm");
    editor2.begin_edit(false);
    let _ = editor2.on_key(CodeEditorKey::End, CodeEditorModifiers::default(), false);
    assert!(editor2.trigger_completion(false));
    assert!(editor2.confirm_completion(false));
    assert_eq!(editor2.text(), "// 日本語 smoothstep(edge0, edge1, x)");

    // MAX_DSL_TEXT_BYTES cap rejects completion & template insertion fail-closed
    let pad = "a".repeat(alchemy_shared_sim::MAX_DSL_TEXT_BYTES - 3);
    editor2.reset_from_snapshot(&format!("{pad} sm"));
    editor2.begin_edit(false);
    let _ = editor2.on_key(CodeEditorKey::End, CodeEditorModifiers::default(), false);
    assert!(editor2.trigger_completion(false));
    assert!(!editor2.confirm_completion(false));
    assert!(!editor2.insert_template("formula.template.toggle", false));
    assert_eq!(editor2.text().len(), alchemy_shared_sim::MAX_DSL_TEXT_BYTES);
}
