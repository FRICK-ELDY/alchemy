# Alchemy — 改善提案書（2026-12-12）

> 起点: [specific-weaknesses-2026-12-12.md](specific-weaknesses-2026-12-12.md)（採用マイナス 13 件・-20点）。
> 前回 [improvement-plan-2026-12-07.md](archive/2026-12-07/improvement-plan-2026-12-07.md) の 12 項目は **8 件クローズ、2 件部分解消（W2/W11）、2 件後継（W6/W9）、1 件継続（W7）**。

## P0（最優先：互換性・信頼境界の修復）

### P0-1. S24 `RenderFrame` の署名互換性修復と異版回帰ゲート（W1 / -3）
- **対象**: `protocol/proto/render_frame.proto`, `protocol/src/lib.rs`, `protocol/src/wire_crypto.rs`, `.github/workflows/protocol-ci.yml`
- **対応**:
  1. `visual_overrides` 追加に伴う署名バイト変化を入口で識別できるよう `PROTOCOL_PIN` を更新する（または署名ドメインと配信能力を明示的に版管理する）。署名は一切緩めない。
  2. 前リリース相当の golden バイトと現行スキーマを双方向検証するテストを `protocol-ci.yml` に追加する。
- **完了条件**: 異版クライアント/ホストがサイレントに Frame 破棄されるのではなく、入室/接続境界で明示的に識別・拒否されること。

### P0-2. `architecture/` の保証表・信頼境界表・現行地図を S28 時点へ同期（W2 / -3）
- **対象**: `.workspace/0_doc/architecture/trust-boundary.md`, `client.md`, `world-server.md`, `protocol.md`, `current/`, `.github/pull_request_template.md`, `.cursor/rules/code-review.mdc`
- **対応**:
  1. `trust-boundary.md` に「編集 op（12 種＋バッチ）× 発行者 × 検証箇所（host / world）× 失敗時の挙動」の表を追加する。
  2. `client.md` から撤去済み制約（16 スロット上限）や実装済み機能（Dual-AST Kernel・編集 ACL）の古い非保証表記を更新し、`world-server.md` / `protocol.md` / `current/` を S28 に合わせる。
  3. PR テンプレートに「`architecture/` 更新 or 不要の理由」欄を設け、`code-review.mdc` の確認項目にする。
- **完了条件**: S1〜S28 で追加された権限・ワイヤ・永続化境界が `architecture/` の正本から辿れること。

---

## P1（高優先：性能増幅・境界整合・CI 緑化）

### P1-1. snapshot queryable の封緘済みキャッシュ・ロック外構築・レート制限（W4 / -2）
- **対象**: `client/host-server/src/main.rs`, `client/host-server/src/live_edit.rs`, `client/app/src/bus/frame/mod.rs`
- **対応**:
  1. `scene_rev`（または `op_chain_hash`）をキーに封緘済み snapshot を 1 件キャッシュし、tip が進んだときだけ S17 COW スナップショットから `live_edit` ロック外で再構築する。
  2. `session_pub` 単位のトークンバケットを設け、Interest 進入時は増分 catchup を優先する。
- **完了条件**: 同一 `scene_rev` への連続 snapshot 要求が物理 tick の Mutex をブロックせずキャッシュ応答されること。

### P1-2. S25 破壊的 Save 拒否の権限ベース化と `verify_ripple/3` 経由化（W3 / -2）
- **対象**: `world-server/lib/world/rooms/scene.ex`, `world-server/lib/world/verifier.ex`, `.workspace/0_doc/architecture/world-server.md`
- **対応**:
  1. 件数しきい値（`>= 2 -> 0`）をやめ、権限ベース（例: owner 以外の Save による canonical 実体 despawn 上限、または owner 明示操作限定）に再設計する。
  2. 判定を `World.Verifier.verify_ripple(room_id, :save, ctx)` 経由に移し、`world-server.md` の保証表に明記する。
- **完了条件**: `verify_ripple/3` に本番呼び出し元があり、1 件残し回避や所有者全削除の誤拒否が起きないこと。

### P1-3. ローカル CI 緑化（Windows 並行テスト修正 + 依存監査の承認回し）（W8 / -1, W6 / -1）
- **対象**: `client/app/src/operator_prefs.rs`, `auth-server/mix.lock`, `assets-server/mix.lock`, `world-server/mix.lock`, `.github/workflows/world-server-ci.yml`
- **対応**:
  1. `REMEMBER_CLEAR_EPOCH` をグローバル `AtomicU64` から注入可能なハンドル型へ移し、テストの poison 連鎖を絶つ（Windows 全件テスト 0 failures を確認）。
  2. `decimal 3.2.0` / `hpax 1.1.0` について到達可能性メモを添えて人の承認を得て更新し、3 サービスの `mix hex.audit` と `main` の World CI を緑に戻す。
  3. 日次 `schedule:` の `hex.audit` / `cargo deny` ジョブを追加する。

### P1-4. 計画交代・CrashPromote の `op_chain_hash` 照合結線と fail-closed 化（W7 / -1）
- **対象**: `client/host-server/src/main.rs`, `client/host-server/src/sim_state.rs`
- **対応**:
  1. 交代時に world 由来の期待 `op_chain_hash` を渡し、`select_best_crash_scene_candidate` を本番経路へ結線する。
  2. Planned で `from_sim_state_wire` が `None` の場合は fail-closed（起動停止または明示的 Cold 降格＋ログ/メトリクス）にする。

---

## P2（中優先：構造負債・未配線 API・残件収束）

### P2-1. 巨大ファイルの分割と `DashState` 境界整理（W5 / -2）
- **対象**: `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/xr/core.rs`, `client/app/src/spatial_lens/extract/mod.rs`, `client/app/src/system_ui/dash/state.rs`
- **対応**: Desktop/XR 共通のツール状態（Gizmo/Lens/ラジアル）を `client-core` へ切り出し、`DashState` の資格情報・接続編集と入室状態を型で分離する。CI で「本番 2,000 行超ファイル一覧」を可視化する。

### P2-2. S28 未配線 API の本番結線と `allow(dead_code)` 棚卸し（W11 / -1, W10 / -1）
- **対象**: `client/app/src/spatial_lens/extract/mod.rs`, `client/app/src/surface/desktop/mod.rs`, `client/` 全般
- **対応**: Hierarchy 検索入力 UI と EntityId 採番を本番経路へ結線（または未完成ならスコープを明示）。`allow(dead_code)` 120 件を棚卸しし、完了済みスライスの古い注記とモジュール文書（`material.rs`, `spatial_lens/mod.rs`, `scene/mod.rs`）を更新する。

### P2-3. 状態表現の並走整理（W9 / -1）
- **対象**: `client/host-server/src/sim/epoch.rs`, `client/host-server/src/live_edit.rs`
- **対応**: `sync_dirty_sheet_to_arena_work` と `apply_sim_patches` の実行順・競合ルールを表とテストで固定し、`live_edit.rs` 冒頭文書を S26 時点へ更新する。

### P2-4. 部分失敗の残件収束（W12 / -1, W13 / -1） — **出荷中**
- **対象**: `world-server/lib/world/moderation/voice_reports.ex`, `client/host-server/src/inventory_despawn.rs`, `client/host-server/src/host_loop.rs`
- **対応**: 通報クリップ PUT 前の `put_pending` 墓標（所有行ありは sweep スキップ）と、オーバーレイ脱スポーン再取得打切りの `OverlayResyncTracker`（メトリクス＋後続 install 突き合わせ）。
