---
id: s-840
slug: refactor-app-surface-xr-500
status: planned
area: [client]
depends_on: [s-832]
---

# s-840 — 500 行ルールへ適合: client/app/surface/xr の分割

対応 Issue: [#840](https://github.com/FRICK-ELDY/alchemy/issues/840) · 親計画: [500行ルール リファクタリング計画](../../memo/file-size-500-refactor-slice-plan.md)

## 届ける結果

5 ファイルを保証の単位（フォルダ）と操作の単位（ファイル）の二層に分割し、公開 API と振る舞いを変えずに全ファイルを 500 行以下へ収める。（体感の変化はなし。構造整理のみ）

## 保証する / 保証しない

- **保証する**:
  - 対象ファイルおよび分割で新設するソースファイル（`tests.rs` を除く）が 500 行以下に収まる
  - 公開 API・ワイヤ形式・権限チェック・決定性・既存テストの期待値を変えない（構造の移動のみ）
  - ライセンス階層（`.cursor/rules/license-and-boundaries.mdc`）と層間インターフェース原則を維持する
- **保証しない**:
  - 機能追加・バグ修正・性能改善（別スライスで扱う）
  - 依存クレートの追加・更新
  - `tests.rs` 自体の 500 行以下化（CI の判定対象外。将来の整理対象）

## 対象ファイル（5 件）

| 対象ファイル | 総行数 | 本体行数 | インラインテスト行数 |
|:---|---:|---:|---:|
| `client/app/src/surface/xr/core/frame.rs` | 2287 | 2287 | 0 |
| `client/app/src/surface/xr/wgpu_overlays.rs` | 1339 | 1262 | 77 |
| `client/app/src/surface/xr/wgpu_session.rs` | 739 | 739 | 0 |
| `client/app/src/surface/xr/render_model.rs` | 603 | 603 | 0 |
| `client/app/src/surface/xr/core/grab_scale.rs` | 562 | 562 | 0 |

## 分割方針

- **二層分割**（`.cursor/rules/implementation.mdc`）: フォルダ＝保証の単位（不変条件の境界）、ファイル＝その保証内の操作・ユースケース。各ファイルは 500 行以下を目安にする。
- 非リーフの `mod.rs` / `lib.rs` は `mod` 宣言・個別 `pub use`（glob 再エクスポート禁止）・`//!` ドキュメントの配線専用に留める。
- ディレクトリ形式は `foo/mod.rs` で統一し、肥大化したユニットテストは `tests.rs` に外出しする。
- 作業前に、対象ファイルの本体行数を `#[cfg(test)] mod` ブロック単位で再計測する。
- `utils.rs` / `helpers.rs` / `types.rs` / `errors.rs` のような種類別ファイルは作らない。

## 完了条件

- [ ] 対象ファイルおよび新設サブモジュール（`tests.rs` を除く）がすべて 500 行以下である
- [ ] `.scripts/check-pr-hygiene.sh` がエラーなしで通過する
- [ ] lint が緑である（Rust: `cargo fmt --check` と対象 manifest での `cargo clippy -- -D warnings`）
- [ ] 公開 API・振る舞い・テストの期待値が変わっていない（構造の移動のみ）
- [ ] 検証 `cargo test --manifest-path client/Cargo.toml -p client` が緑である
- [ ] 完了 PR で本スライスの `status` を `done` に更新し、PR 本文に `Closes #840` を記載する
