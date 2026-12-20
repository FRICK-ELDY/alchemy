//! 上部ツールバーと左右のサイドパネル。
//!
//! 保証: 画面遷移・更新・コピーなどの要求は `Action` として返し、適用は `App` 側でまとめて行う。
//! 例外: 入力欄（検索語・「テストを隠す」）は即時反映のためパネルが `App` の該当フィールドを直接書き換える。
//! 非保証: 一覧は先頭 200 件、検索結果は先頭 40 件のみ表示する。

use super::canvas::{INCOMING_COLOR, OUTGOING_COLOR};
use super::{App, Diff};
use crate::model::{LINE_GUIDELINE, Lang, Snapshot, SourceFile, UnitKind};
use crate::view::{Target, View};
use eframe::egui::{self, Color32, RichText};
use std::collections::{BTreeSet, HashMap};

const LIST_LIMIT: usize = 200;
const SEARCH_LIMIT: usize = 40;
const WARN: Color32 = Color32::LIGHT_RED;

/// パネルからの要求。
#[derive(Clone, Copy, Debug)]
pub(super) enum Action {
    /// 対象へ移動・選択し、カメラを中央に合わせる。
    Focus(Target),
    /// 表示対象を切り替える。
    View(View),
    /// 全体が収まるようカメラをリセットする。
    Fit,
    /// 次の待機を待たず再スキャンする。
    Refresh,
    /// 現在のグラフを Mermaid 形式でクリップボードへコピーする。
    CopyMermaid,
}

/// 上部ツールバー（パンくず・フィルタ・フィット・Mermaid コピー・更新状態）。
pub(super) fn top(ui: &mut egui::Ui, app: &mut App) -> Vec<Action> {
    let mut actions = Vec::new();
    ui.horizontal(|ui| {
        ui.strong("code-map");
        ui.separator();

        // パンくずリスト
        if ui.button("全体 (ユニット)").clicked() {
            actions.push(Action::View(View::Units));
        }
        if let View::Files(u) = app.view
            && let Some(unit) = app.snapshot.as_ref().and_then(|s| s.units.get(u))
        {
            ui.label(">");
            ui.strong(&unit.name);
        }

        ui.separator();
        ui.checkbox(&mut app.filter.hide_tests, "テストを隠す");

        if ui.button("全体フィット").clicked() {
            actions.push(Action::Fit);
        }
        if ui.button("Mermaidコピー").clicked() {
            actions.push(Action::CopyMermaid);
        }
        if app.recently_copied() {
            ui.colored_label(Color32::from_rgb(110, 230, 140), "コピーしました");
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("今すぐ更新").clicked() {
                actions.push(Action::Refresh);
            }
            if let Some(s) = app.snapshot.as_ref() {
                let age = s.scanned_at.elapsed().map_or(0, |d| d.as_secs());
                let next = app.interval.as_secs().saturating_sub(age);
                ui.label(RichText::new(format!("最終: {age}秒前 / 次回: {next}秒後")).weak());
            } else {
                ui.label("初回スキャン中…");
            }
        });
    });
    actions
}

/// 左パネル（検索・サマリー・一覧）。
pub(super) fn left(ui: &mut egui::Ui, app: &mut App) -> Vec<Action> {
    let mut actions = Vec::new();
    if let Some(err) = &app.last_error {
        ui.colored_label(WARN, format!("スキャン失敗: {err}"));
        ui.separator();
    }

    ui.label("検索（ユニット名・ファイルパス）:");
    ui.horizontal(|ui| {
        ui.text_edit_singleline(&mut app.search);
        if !app.search.is_empty() && ui.button("×").clicked() {
            app.search.clear();
        }
    });

    let Some(snapshot) = app.snapshot.as_ref() else {
        ui.label("初回スキャン中…");
        return actions;
    };

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if !app.search.trim().is_empty() {
                search_results(ui, snapshot, &app.search, &mut actions);
                ui.separator();
            }
            summary(ui, snapshot, &app.diff, app.cycle_count());
            ui.separator();
            lists(ui, snapshot, &app.diff, &mut actions);
        });
    actions
}

/// 右パネル（選択中の詳細と依存の一覧）。
pub(super) fn right(ui: &mut egui::Ui, app: &App) -> Vec<Action> {
    let mut actions = Vec::new();
    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.heading("詳細");
            let Some(snapshot) = app.snapshot.as_ref() else {
                ui.label("スキャン結果がまだありません。");
                return;
            };
            match app.selected {
                None => {
                    ui.label("ノードをクリックすると依存関係を表示します。");
                    ui.label("ホバーするだけでも矢印が色分けされます。");
                    ui.add_space(6.0);
                    ui.label("・ダブルクリック: ユニット内部へ入る");
                    ui.label("・ドラッグ: 移動 / ホイール: ズーム");
                }
                Some(Target::Unit(u)) => unit_detail(ui, snapshot, u, &mut actions),
                Some(Target::File(f)) => file_detail(ui, app, snapshot, f, &mut actions),
            }
        });
    actions
}

fn search_results(ui: &mut egui::Ui, s: &Snapshot, query: &str, actions: &mut Vec<Action>) {
    let q = query.trim().to_lowercase();
    let mut hits = 0usize;
    ui.label(RichText::new("検索結果（クリックで移動）").strong());
    for (i, unit) in s.units.iter().enumerate() {
        if hits >= SEARCH_LIMIT {
            break;
        }
        if unit.name.to_lowercase().contains(&q) || unit.dir.to_lowercase().contains(&q) {
            hits += 1;
            let label = format!("📦 {} [{}]", unit.name, kind_label(unit.kind));
            if ui.selectable_label(false, label).clicked() {
                actions.push(Action::Focus(Target::Unit(i)));
            }
        }
    }
    for (i, file) in s.files.iter().enumerate() {
        if hits >= SEARCH_LIMIT {
            break;
        }
        if file.path.to_lowercase().contains(&q) {
            hits += 1;
            if ui.selectable_label(false, &file.path).clicked() {
                actions.push(Action::Focus(Target::File(i)));
            }
        }
    }
    if hits == 0 {
        ui.label(RichText::new("一致なし").weak());
    }
}

fn summary(ui: &mut egui::Ui, s: &Snapshot, diff: &Diff, cycles: usize) {
    let oversized = s.files.iter().filter(|f| f.lines > LINE_GUIDELINE).count();
    ui.label(format!(
        "ユニット {} / ファイル {} / 依存 {}",
        s.units.len(),
        s.files.len(),
        s.file_edges.len()
    ));
    if s.git_available {
        ui.label(format!("git 変更: {} 件", s.changed.len()));
    } else {
        ui.label("git 変更: 取得できません");
    }
    ui.label(format!(
        "前回比: 新規 +{} / 削除 -{}",
        diff.added.len(),
        diff.removed
    ));
    ui.label(format!("{LINE_GUIDELINE} 行超: {oversized} 件"));
    if cycles > 0 {
        ui.colored_label(
            Color32::from_rgb(225, 100, 240),
            format!("表示中の循環依存ノード: {cycles}"),
        );
    }
}

fn lists(ui: &mut egui::Ui, s: &Snapshot, diff: &Diff, actions: &mut Vec<Action>) {
    let index: HashMap<&str, usize> = s
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| (f.path.as_str(), i))
        .collect();
    path_list(
        ui,
        "変更中（git）",
        s.changed.iter().map(String::as_str),
        &index,
        actions,
    );
    path_list(
        ui,
        "新規（前回スキャン以降）",
        diff.added.iter().map(String::as_str),
        &index,
        actions,
    );
    ui.collapsing(format!("ユニット ({})", s.units.len()), |ui| {
        for (i, unit) in s.units.iter().enumerate() {
            let label = format!("{}  [{}]", unit.name, kind_label(unit.kind));
            if ui.selectable_label(false, label).clicked() {
                actions.push(Action::Focus(Target::Unit(i)));
            }
        }
    });
}

fn path_list<'a>(
    ui: &mut egui::Ui,
    title: &str,
    paths: impl Iterator<Item = &'a str>,
    index: &HashMap<&str, usize>,
    actions: &mut Vec<Action>,
) {
    let paths: Vec<&str> = paths.collect();
    ui.collapsing(format!("{title} ({})", paths.len()), |ui| {
        for path in paths.iter().take(LIST_LIMIT) {
            match index.get(path) {
                Some(&f) => {
                    if ui.selectable_label(false, *path).clicked() {
                        actions.push(Action::Focus(Target::File(f)));
                    }
                }
                None => {
                    ui.label(RichText::new(*path).weak());
                }
            }
        }
    });
}

fn unit_detail(ui: &mut egui::Ui, s: &Snapshot, u: usize, actions: &mut Vec<Action>) {
    let Some(unit) = s.units.get(u) else {
        return;
    };
    ui.heading(unit.name.as_str());
    ui.label(format!("種別: {}", kind_label(unit.kind)));
    ui.label(format!("ディレクトリ: {}", dir_label(&unit.dir)));
    let members: Vec<&SourceFile> = s.files.iter().filter(|f| f.unit == u).collect();
    let lines: usize = members.iter().map(|f| f.lines).sum();
    ui.label(format!("ファイル数: {} / 総行数: {}", members.len(), lines));
    if ui.button("ファイル一覧を開く").clicked() {
        actions.push(Action::View(View::Files(u)));
    }
    ui.separator();
    let outgoing: BTreeSet<usize> = s
        .unit_edges
        .iter()
        .filter(|e| e.from == u)
        .map(|e| e.to)
        .collect();
    let incoming: BTreeSet<usize> = s
        .unit_edges
        .iter()
        .filter(|e| e.to == u)
        .map(|e| e.from)
        .collect();
    unit_list(
        ui,
        "依存先 (このユニットが使う →)",
        OUTGOING_COLOR,
        &outgoing,
        s,
        actions,
    );
    ui.add_space(6.0);
    unit_list(
        ui,
        "依存元 (このユニットを使う ←)",
        INCOMING_COLOR,
        &incoming,
        s,
        actions,
    );
}

fn unit_list(
    ui: &mut egui::Ui,
    title: &str,
    color: Color32,
    ids: &BTreeSet<usize>,
    s: &Snapshot,
    actions: &mut Vec<Action>,
) {
    ui.colored_label(color, format!("{title}: {}", ids.len()));
    for &id in ids {
        let Some(unit) = s.units.get(id) else {
            continue;
        };
        let label = format!("{}  [{}]", unit.name, kind_label(unit.kind));
        if ui.selectable_label(false, label).clicked() {
            actions.push(Action::Focus(Target::Unit(id)));
        }
    }
}

fn file_detail(ui: &mut egui::Ui, app: &App, s: &Snapshot, f: usize, actions: &mut Vec<Action>) {
    let Some(file) = s.files.get(f) else {
        return;
    };
    let unit_name = s.units.get(file.unit).map_or("?", |u| u.name.as_str());
    ui.heading(file_name(&file.path));
    ui.label(RichText::new(file.path.as_str()).weak());
    ui.label(format!(
        "ユニット: {unit_name} / 言語: {}",
        lang_label(file.lang)
    ));
    let line_text = format!("行数: {}", file.lines);
    if file.lines > LINE_GUIDELINE {
        ui.colored_label(
            WARN,
            format!("{line_text}（{LINE_GUIDELINE} 行超：分割を検討）"),
        );
    } else {
        ui.label(line_text);
    }
    ui.label(format!(
        "git 変更: {}",
        yes_no(s.changed.contains(&file.path))
    ));
    ui.label(format!(
        "前回スキャン以降の新規: {}",
        yes_no(app.diff.added.contains(&file.path))
    ));
    if ui.button("所属ユニットを開く").clicked() {
        actions.push(Action::View(View::Files(file.unit)));
    }
    ui.separator();
    let outgoing: BTreeSet<usize> = s
        .file_edges
        .iter()
        .filter(|e| e.from == f)
        .map(|e| e.to)
        .collect();
    let incoming: BTreeSet<usize> = s
        .file_edges
        .iter()
        .filter(|e| e.to == f)
        .map(|e| e.from)
        .collect();
    file_list(
        ui,
        "依存先 (参照している →)",
        OUTGOING_COLOR,
        &outgoing,
        s,
        actions,
    );
    ui.add_space(6.0);
    file_list(
        ui,
        "依存元 (参照されている ←)",
        INCOMING_COLOR,
        &incoming,
        s,
        actions,
    );
}

fn file_list(
    ui: &mut egui::Ui,
    title: &str,
    color: Color32,
    ids: &BTreeSet<usize>,
    s: &Snapshot,
    actions: &mut Vec<Action>,
) {
    ui.colored_label(color, format!("{title}: {}", ids.len()));
    for &id in ids {
        let Some(file) = s.files.get(id) else {
            continue;
        };
        let owner = s.units.get(file.unit).map_or("?", |u| u.name.as_str());
        let label = format!("{}  [{owner}]", file_name(&file.path));
        if ui.selectable_label(false, label).clicked() {
            actions.push(Action::Focus(Target::File(id)));
        }
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn kind_label(kind: UnitKind) -> &'static str {
    match kind {
        UnitKind::Crate => "Rust",
        UnitKind::MixApp => "Elixir",
    }
}

fn lang_label(lang: Lang) -> &'static str {
    match lang {
        Lang::Rust => "Rust",
        Lang::Elixir => "Elixir",
        Lang::Proto => "Proto",
    }
}

fn dir_label(dir: &str) -> &str {
    if dir.is_empty() { "(ルート)" } else { dir }
}

fn yes_no(flag: bool) -> &'static str {
    if flag { "はい" } else { "いいえ" }
}
