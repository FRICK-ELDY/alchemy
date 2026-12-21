# Alchemy — 改善計画（2026-12-22）

> 起点: [evaluation-2026-12-22.md](evaluation-2026-12-22.md) / [specific-weaknesses-2026-12-22.md](specific-weaknesses-2026-12-22.md)（採用マイナス -13点・11項目）。
> 前回改善計画（2026-12-12）は P0/P1 の全 6 項目がクローズ、P2 も 2/4 完了・2/4 部分完了。今回分を P0〜P2 に整理する。

---

## P0（最優先：セキュリティ・契約の食い違い）

### P0-1: Formula / Dual-AST Ring 1 書込の編集 ACL 統合（W1・-2）
- **対象**: `client/shared-sim/src/dual_ast/kernel/formula_registry.rs`, `client/host-server/src/live_edit/snapshot.rs`, `client/host-server/src/edit/acl/subtree_lock.rs`, `.workspace/0_doc/architecture/trust-boundary.md`
- **作業**:
  1. `FormulaRoot` に最終書込アクター `sub`（または区画所有者）を保持し、`apply_logic_ring1_effect` で人の `EditProposal` と同じ ACL（保護ロック・サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定）を評価する。あるいは compile 時に同一区画・非ロック対象へ限定して fail-closed にする。
  2. 否定系テスト（ロック済み部品・他人区画・他人の Context Radial への Formula 書込拒否）を追加。
  3. `trust-boundary.md` L18 の非保証記述を更新（co-editor 本番付与の前提条件とする）。

### P0-2: Frame 配信周期（60Hz vs 30Hz）の正本とコードの一致（W2・-2）
- **対象**: `client/host-server/src/host_loop/mod.rs`, `client/host-server/src/main.rs`, `.workspace/0_doc/architecture/protocol.md`, `.workspace/0_doc/architecture/current/07_protocol.md`, `.workspace/0_doc/architecture/trust-boundary.md`, `.workspace/0_doc/architecture/client.md`
- **作業**:
  1. 現行の配信周期（`NET_HZ=30`、物理 `PHYSICS_HZ=60`）を正とするか、60Hz 配信へ引き上げるかを決定する。
  2. 正本ドキュメント群と `main.rs` 冒頭コメントの周波数を 100% 一致させる。

---

## P1（高優先：WAN 機能欠落・CI 緑化）

### P1-1: WAN zenohd ACL への `…/edit_log` 追加（W3・-1）
- **対象**: `relay-server/config.wan.json5`, `relay-server/config.wan.e2e.json5`, `.scripts/check-wan-acl-e2e-coverage.sh`, `.workspace/0_doc/architecture/trust-boundary.md`
- **作業**:
  1. `…/snapshot` と同型で host queryable / guest get に `…/edit_log` を許可。
  2. `check-wan-acl-e2e-coverage.sh` と WAN E2E に増分 catchup 検証を追加し、`trust-boundary.md` L95 を更新。

### P1-2: ローカル CI（`ci.sh world`）の 3 件失敗解消（W6・-1）
- **対象**: `world-server/docker-compose.yml`, `.scripts/ci.sh`, `world-server/test/world_web/plugs/web_guest_static_test.exs`
- **作業**:
  1. `world-server/docker-compose.yml` に `../client/web-guest/static/public` を読み取り専用マウントし、`ALCHEMY_WEB_GUEST_STATIC_DIR` で渡す（P1-3 の `protocol/testdata` と同型）。
  2. `./.scripts/ci.sh world` が 485 tests, 0 failures で通ることを確認。

### P1-3: client clippy の `--all-targets` ゲート化（W5・-1）
- **対象**: `.github/workflows/rust-ci.yml`, `.scripts/ci.sh`, `client/` 配下のテストファイル
- **作業**:
  1. テストバイナリの clippy エラー 45 件（未使用 import、`field_reassign_with_default` 等）を解消。
  2. `rust-ci.yml` と `ci.sh` の client clippy に `--all-targets` を追加し、`wt-gateway` と基準を揃える。

### P1-4: `Auto update PR branches` の常時失敗解消（W11・-1）
- **対象**: `.github/workflows/auto-update-branch.yml`
- **作業**:
  1. リポジトリ Secrets に `UPDATE_BRANCH_TOKEN` を設定する（人の作業）。
  2. 未設定時は毎 push を赤にせず skip（neutral）とし、`daily-deps-audit.yml` と同じ日次ジョブで 1 回だけ警告する運用へ変更。

---

## P2（中優先：ドキュメント整理・技術的負債・XR パリティ）

### P2-1: `architecture/` 保証表の簡潔化と `wt-gateway.md` 新設（W10・-1）
- **対象**: `.workspace/0_doc/architecture/trust-boundary.md`, `client.md`, `overview.md`, `wt-gateway.md`（新設）
- **作業**:
  1. 保証表セルからスライス ID の経緯羅列を末尾の参照表へ逃がし、現行の保証/非保証を簡潔に読める形へ戻す。
  2. `client.md` の古い記述（XPBD / protobuf。30Hz は実配信と一致のため対象外）と `overview.md` のワイヤー可視化・Web Guest 経路を更新し、`wt-gateway.md` を新設。

### P2-2: 並走系統の引退条件明文化と `allow(dead_code)` の CI 可視化（W7・W8・W9・計 -3）
- **対象**: `.scripts/check-pr-hygiene.sh`, `client/host-server/src/sim/epoch/`, `client/app/src/system_ui/`, `client/app/src/world_ui/`
- **作業**:
  1. `check-pr-hygiene.sh` に `allow(dead_code)` 新規追加時の理由必須チェックと総数ログを追加。
  2. Sheet sync → SimPatch、`system_ui` → UIX（Phase B）の引退条件と目標期日をスライス化。

### P2-3: Dev Tool の XR 結線（W4・-1）
- **対象**: `client/app/src/dev_tool/`, `client/app/src/surface/xr/core/frame/context_step.rs`
- **作業**:
  1. Common Tools スライス計画（s-933〜s-936）に沿って Dev Tool を XR ハンド装備・Context Radial へ結線する。
