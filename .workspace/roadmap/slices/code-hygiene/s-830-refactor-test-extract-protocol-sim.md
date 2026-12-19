---
id: s-830
slug: refactor-test-extract-protocol-sim
status: planned
area: [protocol, relay, shared-sim]
depends_on: []
---

# s-830 — 500 行ルールへ適合: protocol・relay-agent・shared-sim のテスト外出し

対応 Issue: [#830](https://github.com/FRICK-ELDY/alchemy/issues/830) · 親計画: [500行ルール リファクタリング計画](../../memo/file-size-500-refactor-slice-plan.md)

## 届ける結果

本体がすでに 500 行以下で、インラインテストによって 500 行を超えている 17 ファイルから `#[cfg(test)] mod` を `tests.rs` へ外出しし、振る舞いを変えずに 500 行以下へ収める。（体感の変化はなし。構造整理のみ）

## 保証する / 保証しない

- **保証する**:
  - 対象ファイルおよび分割で新設するソースファイル（`tests.rs` を除く）が 500 行以下に収まる
  - 公開 API・ワイヤ形式・権限チェック・決定性・既存テストの期待値を変えない（構造の移動のみ）
  - ライセンス階層（`.cursor/rules/license-and-boundaries.mdc`）と層間インターフェース原則を維持する
- **保証しない**:
  - 機能追加・バグ修正・性能改善（別スライスで扱う）
  - 依存クレートの追加・更新
  - `tests.rs` 自体の 500 行以下化（CI の判定対象外。将来の整理対象）

## 対象ファイル（17 件）

| 対象ファイル | 総行数 | 本体行数 | インラインテスト行数 |
|:---|---:|---:|---:|
| `protocol/src/edit_field.rs` | 759 | 476 | 283 |
| `protocol/src/space_transport.rs` | 727 | 482 | 245 |
| `protocol/src/voice_report_intake.rs` | 809 | 355 | 454 |
| `protocol/src/wire_aead.rs` | 550 | 385 | 165 |
| `protocol/src/wire_crypto.rs` | 585 | 322 | 263 |
| `relay-agent/src/wt_allocate.rs` | 992 | 385 | 607 |
| `client/shared-sim/src/bridge.rs` | 795 | 396 | 399 |
| `client/shared-sim/src/delta_codec.rs` | 544 | 299 | 245 |
| `client/shared-sim/src/demo.rs` | 559 | 477 | 82 |
| `client/shared-sim/src/dual_ast/mod.rs` | 1319 | 17 | 1302 |
| `client/shared-sim/src/ids.rs` | 697 | 467 | 230 |
| `client/shared-sim/src/scene_store/op_chain.rs` | 525 | 289 | 236 |
| `client/shared-sim/src/scene_store/room_snapshot.rs` | 667 | 311 | 356 |
| `client/shared-sim/src/sim_pages/adapter.rs` | 887 | 396 | 491 |
| `client/shared-sim/src/sim_pages/arena.rs` | 574 | 373 | 201 |
| `client/shared-sim/src/slot_undo.rs` | 635 | 305 | 330 |
| `client/shared-sim/src/topology.rs` | 568 | 418 | 150 |

## 分割方針

- 本体行数はすでに 500 行以下のため、**インラインの `#[cfg(test)] mod` を `tests.rs` へ外出しする**ことを基本とする。テスト補助モジュールがファイル途中に挟まっている場合があるため、作業前に本体行数を `#[cfg(test)] mod` ブロック単位で再計測する。
- 対象が `foo.rs` の場合は先に `foo/mod.rs` へディレクトリ化してから `foo/tests.rs` を置く（`foo.rs` と `foo/` の混在禁止）。
- クレートルート（`main.rs` / `build.rs`）と `src/bin/*.rs` は `mod.rs` 化の対象外。子モジュールは Rust の規約上のパスに置く（例: `src/bin/x.rs` なら `src/bin/x/tests.rs`）。
- 親モジュールには `#[cfg(test)] mod tests;` を残し、`use super::*;` でプライベート参照を維持する。

## 完了条件

- [ ] 対象ファイルおよび新設サブモジュール（`tests.rs` を除く）がすべて 500 行以下である
- [ ] `.scripts/check-pr-hygiene.sh` がエラーなしで通過する
- [ ] lint が緑である（Rust: `cargo fmt --check` と対象 manifest での `cargo clippy -- -D warnings`）
- [ ] 公開 API・振る舞い・テストの期待値が変わっていない（構造の移動のみ）
- [ ] 検証 `cargo test --manifest-path protocol/Cargo.toml` が緑である
- [ ] 検証 `cargo test --manifest-path relay-agent/Cargo.toml` が緑である
- [ ] 検証 `cargo test --manifest-path client/Cargo.toml -p alchemy-shared-sim` が緑である
- [ ] 完了 PR で本スライスの `status` を `done` に更新し、PR 本文に `Closes #830` を記載する
