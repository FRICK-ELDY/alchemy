---
id: s-831
slug: refactor-test-extract-host-audio-crates
status: planned
area: [host, audio, voice]
depends_on: []
---

# s-831 — 500 行ルールへ適合: host-server・audio・voice・補助クレートのテスト外出し

対応 Issue: [#831](https://github.com/FRICK-ELDY/alchemy/issues/831) · 親計画: [500行ルール リファクタリング計画](../../memo/file-size-500-refactor-slice-plan.md)

## 届ける結果

本体がすでに 500 行以下で、インラインテストによって 500 行を超えている 12 ファイルから `#[cfg(test)] mod` を `tests.rs` へ外出しし、振る舞いを変えずに 500 行以下へ収める。（体感の変化はなし。構造整理のみ）

## 保証する / 保証しない

- **保証する**:
  - 対象ファイルおよび分割で新設するソースファイル（`tests.rs` を除く）が 500 行以下に収まる
  - 公開 API・ワイヤ形式・権限チェック・決定性・既存テストの期待値を変えない（構造の移動のみ）
  - ライセンス階層（`.cursor/rules/license-and-boundaries.mdc`）と層間インターフェース原則を維持する
- **保証しない**:
  - 機能追加・バグ修正・性能改善（別スライスで扱う）
  - 依存クレートの追加・更新
  - `tests.rs` 自体の 500 行以下化（CI の判定対象外。将来の整理対象）

## 対象ファイル（12 件）

| 対象ファイル | 総行数 | 本体行数 | インラインテスト行数 |
|:---|---:|---:|---:|
| `client/host-server/src/intent_rate.rs` | 604 | 308 | 296 |
| `client/host-server/src/network_worker/mod.rs` | 1490 | 58 | 1432 |
| `client/host-server/src/presence.rs` | 630 | 376 | 254 |
| `client/host-server/src/room_token/verify.rs` | 537 | 158 | 379 |
| `client/host-server/src/scrub.rs` | 689 | 353 | 336 |
| `client/host-server/src/session.rs` | 1138 | 416 | 722 |
| `client/audio-io/src/codec.rs` | 652 | 247 | 405 |
| `client/audio-io/src/receive.rs` | 678 | 308 | 370 |
| `client/voice-bus/src/audio_tx.rs` | 730 | 396 | 334 |
| `client/trust/src/manifest.rs` | 509 | 198 | 311 |
| `client/ui-text/src/tier2.rs` | 602 | 419 | 183 |
| `client/zenoh-connect/src/allocate.rs` | 983 | 433 | 550 |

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
- [ ] 検証 `cargo test --manifest-path client/Cargo.toml -p host-server -p alchemy-audio-io -p alchemy-voice-bus -p alchemy-client-trust -p alchemy-ui-text -p zenoh-connect` が緑である
- [ ] 完了 PR で本スライスの `status` を `done` に更新し、PR 本文に `Closes #831` を記載する
