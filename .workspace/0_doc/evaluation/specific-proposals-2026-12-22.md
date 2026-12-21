# Alchemy — 提案統合一覧（まとめ / 2026-12-22）

> 評価対象: `main` `5054ae31`。第1評価者 [Opus 5.5](opus/opus-specific-proposals-2026-12-22.md) と第2評価者（第2系統・grok-4.7-high 代替）[提案](gpt/gpt-specific-proposals-2026-12-22.md) の提案（0点）を統合した。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

---

## 運営側コア

### auth-server・assets-server

- **最小クレームと短命キャッシュによる主体ライフサイクル伝達、VCS clone/fetch と Origin Cert 本番鍵運用、読み取り系緩やか RL（継続）** `0`
  > グループ・本格運用に向けて JWT 肥大を避ける設計と、VCS の参照閉包・転送再開・独立鍵運用を次段に置く。
  > 対象ファイル: `auth-server/lib/auth/token.ex`, `assets-server/lib/assets/vcs/`

### world-server

- **`ALCHEMY_EXPECTED_OP_CHAIN_HASH` / `ALCHEMY_PREV_HOST_PUB` の world → HostSupervisor 本番注入（新規・両者合意）** `0`
  > host 側の fail-closed 検疫は閉じたが、期待値を渡す側（world の handover/promote 応答と HostSupervisor の env 注入）が未配線。ここを繋ぐと S25 検疫昇格が E2E で完結する。
  > 対象ファイル: `world-server/lib/world/rooms/`, `client/app/src/host_supervisor/`, `client/host-server/src/boot_resume.rs`

- **co-editor の world 正本付与と Permissions UI（継続・両者合意）** `0`
  > ただし **W1（Formula Ring 1 の ACL 迂回）を塞いでから** 本番付与を有効化すること。
  > 対象ファイル: `world-server/lib/world/rooms/`, `client/host-server/src/session/`

- **GatewayNotify（kick / revoke 通知）の durable outbox 化（新規・両者合意）** `0`
  > 現行 750ms best-effort を auth の relation outbox と同型の DB 行＋再送ワーカーへ引き上げ、kick 後ゲストの残留窓を閉じる。あわせて prod での `:auth_internal_token` フォールバック禁止。
  > 対象ファイル: `world-server/lib/world/gateway_notify.ex`, `wt-gateway/src/revoke.rs`

## 共通契約・シミュレーション

### protocol/ ・ client/shared-sim

- **Formula Ring 1 の許可帯スキーマ固定と Logic 予算超過の Inspector 可視化（新規）** `0`
  > W1 の ACL 適用に加え、グラフが書いてよい ComponentKind / field 帯をレジストリで固定し、予算間引き（4096 ops/tick、4 writes/sec）が発生したコンポーネントを Inspector に表示する。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/effects.rs`, `client/app/src/spatial_lens/`

- **Formula DSL の cargo-fuzz と AST 差分の性質テスト（新規）** `0`
  > `parse → typecheck → format → parse` の往復 fuzz と、決定的 PRNG による AST Diff Apply 性質テスト。
  > 対象ファイル: `client/shared-sim/src/dual_ast/ast/formula_dsl/`, `client/shared-sim/src/dual_ast/diff/`

- **AVBD での ConeCollider 対応（または凸包近似）と 3 層 ID 永続化・異版タグ回帰（新規・継続）** `0`
  > ConeMesh と物理の差を埋めるか Inspector で明示する。また配布タグからの異版契約回帰、SceneStore/Undo 性質テストを継続。
  > 対象ファイル: `client/shared-sim/src/rigid_solver/avbd/`, `protocol/tests/render_frame_pin_compat.rs`

## ホストユーザー端末

### client/host-server ・ client/app

- **snapshot キャッシュの encode 済み `Bytes` 保持によるコピー・再署名削減（新規・W4 の続き）** `0`
  > `SceneSnapshotCache` ヒット時の深い clone と再署名を省き、Interest 集中時の CPU を下げる。
  > 対象ファイル: `client/host-server/src/snapshot_query.rs`

- **`system_ui` → UIX Phase B（`AdaptedLayout` 廃止）のスライス化、Dev Tool の XR 結線と Common Tools 移行、Web Guest 編集・切断復旧（新規）** `0`
  > W9（並走）と W4（XR 未結線）の次段。Common Tools（s-933〜s-936）へ Dev Tool を載せ、XR 手首/Context から起動できるようにする。
  > 対象ファイル: `client/app/src/world_ui/`, `client/app/src/dev_tool/`, `client/web-guest/`

## 転送・公開エッジ

### relay-server / relay-agent / wt-gateway

- **wt-gateway 内部 HTTP の既存クレート化（または厳格仕様固定）と名前空間別 CCU/帯域予算可視化（新規）** `0`
  > 手書き HTTP/1.1 パーサを既存 hyper 系へ寄せるか（依存追加時は人に回す）、単一 `Content-Length`・chunked 拒否をテスト固定する。
  > 対象ファイル: `wt-gateway/src/internal_http.rs`, `wt-gateway/src/metrics.rs`

## 横断評価・Optional Profile

### テスト・配布・DX

- **性能基準点（Formula tick / AVBD / Dual Editor / WT 往復）の p95 固定と Windows 配布物のコード署名・来歴証明（SLSA）（新規・継続）** `0`
  > 対象ファイル: `.github/workflows/windows-release.yml`, `.github/workflows/voice-load-e2e.yml`

### Optional Profile

- **BillingProvider / market-server（BSL-1.1）（継続・目標）** `0`
  > ディレクトリ未設置のため評価対象外。新設時は直下に BSL-1.1 `LICENSE` を置く。

---

**提案合計: 0点（12項目）**
