//! GUI 本体。状態の保持、バックグラウンド結果の反映、画面構成を担う。
//!
//! 保証: スキャン結果の差し替えはフレーム先頭（`poll`）でのみ行い、描画中に `Snapshot` が変わらない。
//! 保証: 前回スキャンとの差分（新規・削除）は直前の 1 回分だけを表す。
//! 非保証: 時刻表示を更新するため 1 秒ごとに再描画する（待機中もわずかに CPU を使う）。

mod canvas;
mod legend;
mod marks;
mod side;

use crate::model::Snapshot;
use crate::refresh::{Message, Refresher};
use crate::view::{self, Target, View, ViewFilter, ViewGraph};
use canvas::Camera;
use eframe::egui;
use side::Action;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 直前のスキャンからの変化。
#[derive(Debug, Default)]
pub struct Diff {
    /// 今回新たに現れたファイルのパス。
    pub added: BTreeSet<String>,
    /// 今回消えたファイルの数。
    pub removed: usize,
}

/// 組み立て済みのグラフ。世代番号・表示対象・フィルタが一致する間は再利用する。
struct CachedGraph {
    generation: u64,
    view: View,
    filter: ViewFilter,
    graph: ViewGraph,
}

/// アプリ全体の状態。
pub struct App {
    interval: Duration,
    refresher: Refresher,
    snapshot: Option<Snapshot>,
    generation: u64,
    last_error: Option<String>,
    diff: Diff,
    view: View,
    filter: ViewFilter,
    selected: Option<Target>,
    search: String,
    camera: Camera,
    cache: Option<CachedGraph>,
    copied_at: Option<Instant>,
}

impl App {
    /// 起動時に呼ばれる。日本語フォントを登録し、定期スキャンを開始する。
    /// スキャン用スレッドを起動できなければ `Err`。
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        root: PathBuf,
        interval: Duration,
    ) -> std::io::Result<Self> {
        install_japanese_font(&cc.egui_ctx);
        let refresher = Refresher::spawn(root, interval, cc.egui_ctx.clone())?;
        Ok(Self {
            interval,
            refresher,
            snapshot: None,
            generation: 0,
            last_error: None,
            diff: Diff::default(),
            view: View::Units,
            filter: ViewFilter::default(),
            selected: None,
            search: String::new(),
            camera: Camera::default(),
            cache: None,
            copied_at: None,
        })
    }

    pub(super) fn cycle_count(&self) -> usize {
        self.cache
            .as_ref()
            .map_or(0, |c| c.graph.cycle_nodes.iter().filter(|&&b| b).count())
    }

    pub(super) fn recently_copied(&self) -> bool {
        self.copied_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
    }

    /// 届いているスキャン結果を反映する。
    fn poll(&mut self) {
        while let Some(message) = self.refresher.try_recv() {
            match message {
                Message::Snapshot(snapshot) => self.apply(*snapshot),
                Message::Failed(err) => self.last_error = Some(err),
            }
        }
    }

    /// 新しいスナップショットを反映する。選択と表示対象は添字ではなく名前・パスで引き継ぎ、
    /// 消えた対象は未選択・全体表示へ戻す（添字のずれで別の対象を指さないため）。
    fn apply(&mut self, snapshot: Snapshot) {
        let first = self.snapshot.is_none();
        self.diff = diff_between(self.snapshot.as_ref(), &snapshot);
        let prev = self.snapshot.as_ref();
        let selected_key = prev.zip(self.selected).and_then(|(s, t)| key_of(s, t));
        let view_key = match (prev, self.view) {
            (Some(s), View::Files(u)) => key_of(s, Target::Unit(u)),
            _ => None,
        };

        self.selected = selected_key.and_then(|k| find(&snapshot, &k));
        let old_view = self.view;
        self.view = match (self.view, view_key.and_then(|k| find(&snapshot, &k))) {
            (View::Files(_), Some(Target::Unit(u))) => View::Files(u),
            (View::Files(_), _) => View::Units,
            (View::Units, _) => View::Units,
        };
        // 表示中ユニットが消えて全体表示へ戻ったときだけ再フィットする。
        // 同じユニットの添字が変わっただけなら、利用者のパン・ズームを保つ。
        if matches!((old_view, self.view), (View::Files(_), View::Units)) {
            self.camera.fit_pending = true;
        }
        // 注視対象は旧グラフの添字なので捨てる（新グラフの別ノードを指さないように）。
        self.camera.focus_node = None;

        self.generation += 1;
        self.last_error = None;
        self.snapshot = Some(snapshot);
        if first {
            self.camera.fit_pending = true;
        }
    }

    fn apply_action(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Focus(target) => self.focus(target),
            Action::View(view) => self.set_view(view),
            Action::Fit => self.camera.fit_pending = true,
            Action::Refresh => self.refresher.request_now(),
            Action::CopyMermaid => {
                self.ensure_graph();
                if let Some(cache) = self.cache.as_ref() {
                    ctx.copy_text(cache.graph.to_mermaid());
                    self.copied_at = Some(Instant::now());
                }
            }
        }
    }

    fn set_view(&mut self, view: View) {
        if self.view != view {
            self.view = view;
            self.camera.fit_pending = true;
        }
    }

    /// 対象を含む表示へ切り替え、選択してカメラを中央に合わせる。
    fn focus(&mut self, target: Target) {
        let view = match target {
            Target::Unit(_) => View::Units,
            Target::File(f) => match self.snapshot.as_ref().and_then(|s| s.files.get(f)) {
                Some(file) => {
                    if file.is_test {
                        self.filter.hide_tests = false;
                    }
                    View::Files(file.unit)
                }
                None => return,
            },
        };
        self.set_view(view);
        self.selected = Some(target);
        self.ensure_graph();
        if let Some(idx) = self.cache.as_ref().and_then(|c| c.graph.index_of(target)) {
            self.camera.focus_node = Some(idx);
        }
    }

    /// ダブルクリック時の動作。ユニットはその内部へ入り、ファイルは所属ユニットを開いて選択する。
    fn enter(&mut self, target: Target) {
        match target {
            Target::Unit(u) => {
                self.set_view(View::Files(u));
                self.selected = None;
            }
            Target::File(_) => self.focus(target),
        }
    }

    /// 世代・表示対象・フィルタが変わっていればグラフを組み直す。
    fn ensure_graph(&mut self) {
        let Some(snapshot) = self.snapshot.as_ref() else {
            self.cache = None;
            return;
        };
        let fresh = self.cache.as_ref().is_some_and(|c| {
            c.generation == self.generation && c.view == self.view && c.filter == self.filter
        });
        if fresh {
            return;
        }
        self.cache = Some(CachedGraph {
            generation: self.generation,
            view: self.view,
            filter: self.filter,
            graph: view::build(snapshot, self.view, self.filter),
        });
    }

    fn draw_canvas(&mut self, ui: &mut egui::Ui) {
        self.ensure_graph();
        let (Some(snapshot), Some(cache)) = (self.snapshot.as_ref(), self.cache.as_ref()) else {
            ui.centered_and_justified(|ui| {
                ui.label("スキャン結果を待っています…");
            });
            return;
        };
        let selected = self.selected.and_then(|t| cache.graph.index_of(t));
        let marks = marks::compute(snapshot, &cache.graph, &self.search, &self.diff.added);
        let out = canvas::show(ui, &cache.graph, &marks, selected, &mut self.camera);

        let target_of = |i: usize| cache.graph.nodes[i].target;
        let double = out.double_clicked.map(target_of);
        let single = out.clicked.map(target_of);
        let background = out.background_clicked;
        if let Some(target) = double {
            self.enter(target);
        } else if let Some(target) = single {
            self.selected = Some(target);
        } else if background {
            self.selected = None;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.poll();
        let ctx = ui.ctx().clone();
        ctx.request_repaint_after(Duration::from_secs(1));

        let mut actions = Vec::new();
        egui::Panel::top("top").show(ui, |ui| actions.extend(side::top(ui, self)));
        // 上部パネルでフィルタが変わった場合に備え、左パネルの循環件数を現在の状態で揃える。
        self.ensure_graph();
        egui::Panel::left("left")
            .resizable(true)
            .default_size(300.0)
            .show(ui, |ui| actions.extend(side::left(ui, self)));
        egui::Panel::right("right")
            .resizable(true)
            .default_size(320.0)
            .show(ui, |ui| actions.extend(side::right(ui, self)));
        egui::CentralPanel::default().show(ui, |ui| self.draw_canvas(ui));

        for action in actions {
            self.apply_action(&ctx, action);
        }
    }
}

/// 前回と今回のファイル集合の差。前回が無ければ空（初回は全て既存扱い）。
fn diff_between(prev: Option<&Snapshot>, next: &Snapshot) -> Diff {
    let Some(prev) = prev else {
        return Diff::default();
    };
    let old: BTreeSet<&str> = prev.files.iter().map(|f| f.path.as_str()).collect();
    let new: BTreeSet<&str> = next.files.iter().map(|f| f.path.as_str()).collect();
    Diff {
        added: new.difference(&old).map(|p| p.to_string()).collect(),
        removed: old.difference(&new).count(),
    }
}

/// スナップショットをまたいで同じ対象を指すための安定キー（添字は再スキャンで変わりうる）。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Key {
    /// ユニットは（ディレクトリ, 名前）の組で一意に識別する（同名クレート・アプリの衝突を避ける）。
    Unit {
        dir: String,
        name: String,
    },
    File(String),
}

fn key_of(s: &Snapshot, target: Target) -> Option<Key> {
    match target {
        Target::Unit(u) => s.units.get(u).map(|unit| Key::Unit {
            dir: unit.dir.clone(),
            name: unit.name.clone(),
        }),
        Target::File(f) => s.files.get(f).map(|file| Key::File(file.path.clone())),
    }
}

fn find(s: &Snapshot, key: &Key) -> Option<Target> {
    match key {
        Key::Unit { dir, name } => s
            .units
            .iter()
            .position(|unit| &unit.dir == dir && &unit.name == name)
            .map(Target::Unit),
        Key::File(path) => s
            .files
            .iter()
            .position(|file| &file.path == path)
            .map(Target::File),
    }
}

/// Windows の日本語フォントを既定フォントの後ろに追加する（egui 既定フォントは日本語を含まない）。
fn install_japanese_font(ctx: &egui::Context) {
    const CANDIDATES: &[&str] = &[
        "C:\\Windows\\Fonts\\YuGothM.ttc",
        "C:\\Windows\\Fonts\\meiryo.ttc",
        "C:\\Windows\\Fonts\\msgothic.ttc",
    ];
    let Some(bytes) = CANDIDATES.iter().find_map(|path| std::fs::read(path).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "japanese".to_string(),
        Arc::new(egui::FontData::from_owned(bytes)),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        fonts
            .families
            .entry(family)
            .or_default()
            .push("japanese".to_string());
    }
    ctx.set_fonts(fonts);
}
