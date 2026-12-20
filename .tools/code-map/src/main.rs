//! `code-map`: Alchemy リポジトリのソース依存関係を定期的に読み直して表示する GUI。
//!
//! 使い方: `cargo run --release -- [--root <dir>] [--interval-secs <秒>]`（既定: カレントディレクトリ・60 秒）
//!
//! 保証: Rust の `mod` / `use`、Elixir の `defmodule` / `alias`、proto の `import`、Cargo / mix のパス依存を静的テキスト解析で読んだ結果のみを表示する。
//! 非保証: マクロ展開・動的呼び出し・型推論による依存は検出しない。結果は近似であり、設計の正本は `.workspace/0_doc/architecture/` とする。

mod cli;
mod layout;
mod model;
mod refresh;
mod scan;
mod ui;
mod view;

fn main() -> eframe::Result {
    let args = match cli::Args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("code-map")
            .with_inner_size([1480.0, 920.0]),
        ..Default::default()
    };
    eframe::run_native(
        "code-map",
        options,
        Box::new(move |cc| {
            let app = ui::App::new(cc, args.root, args.interval)?;
            Ok(Box::new(app))
        }),
    )
}
