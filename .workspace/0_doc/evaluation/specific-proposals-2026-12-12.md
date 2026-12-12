# Alchemy — 提案統合一覧（まとめ / 2026-12-12）

> 評価対象: `main` `460f83b`。第1評価者 [Opus 5.5](opus/opus-specific-proposals-2026-12-12.md) と第2評価者 [GPT-6.2 Sol](gpt/gpt-specific-proposals-2026-12-12.md) の提案（0点）を統合した。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

---

## 技術評価層 — 運営側コア

### auth-server・assets-server・world-server

- **Save の破壊防止を `World.Verifier.verify_ripple(room_id, :save, ctx)` 経由に移行し、co-editor 正本を world に置く** `0`（Opus）
  > 境界規則の拡張点 `verify_ripple/3` に初の本番呼び出し元を作り、OSS 側は最小権限規則（owner 以外の canonical despawn 上限等）に留める。あわせて co-editor 付与の正本を world 側に置けば、host 交代や改ざん host での権限逸脱を抑えられる。
  > 対象ファイル: `world-server/lib/world/verifier.ex`, `world-server/lib/world/rooms/scene.ex`, `client/host-server/src/session.rs`

- **日次の `hex.audit` / `cargo deny` スケジュールジョブ追加と、`decimal` / `hpax` 更新の到達可能性メモ** `0`（Opus）
  > パスフィルタで `main` の赤が放置されないよう、`schedule:` で日次監査を回す。依存更新は guardrails 上「人に回す」対象として到達可能性メモ付きで承認を得る。
  > 対象ファイル: `.github/workflows/world-server-ci.yml`, `auth-server/mix.lock`, `assets-server/mix.lock`, `world-server/mix.lock`

- **Spatial VCS の clone/fetch・参照閉包完全性と Origin Cert 本番鍵運用、auth の小 claim 設計** `0`（GPT）
  > negotiate/push から転送再開・閉包検証へ拡張し、Origin Cert の本番鍵配布を VCS から独立させる。
  > 対象ファイル: `assets-server/lib/assets/vcs/`, `auth-server/lib/auth/token.ex`

- **（継続）入口ゲート `AccessGate` 集約・個人データ運用文書化・読み取り系緩 RL・年齢区分 refresh 再評価・S2S 連合** `0`（Opus / GPT）
  > 前回からの持ち越し。

## 技術評価層 — 共通契約層

### protocol/ ・ client/shared-sim

- **異版契約の golden バイト双方向回帰ゲート** `0`（GPT）
  > W1 の修正に加え、前リリースの golden バイトと現行 Manifest/Frame/Edit/SimState を双方向照合する CI ゲートを常設する（参考: Buf Breaking Rules）。
  > 対象ファイル: `protocol/proto/`, `protocol/src/wire_crypto.rs`, `.github/workflows/protocol-ci.yml`

- **`SceneSnapshot` の `RenderFrame` からの専用キー分離と `scene_rev` キャッシュ** `0`（Opus）
  > Ring 1（永続 SceneStore）と Ring 3（表示 pose）を別チャネルに分離すれば、W4 の構築コストと `RenderFrame` の責務膨張を同時に解消できる。
  > 対象ファイル: `protocol/proto/render_frame.proto`, `client/host-server/src/main.rs`, `client/app/src/bus/frame/mod.rs`

- **SceneStore / Undo の性質テストと、Dual-AST の部屋全体予算・一時停止可視化** `0`（Opus）
  > 決定的 PRNG によるランダム op 列での収束・Undo/Redo 不変条件テスト。Dual-AST は部屋全体予算と超過時の一時停止理由を Inspector に表示する。
  > 対象ファイル: `client/shared-sim/src/scene_store/`, `client/shared-sim/src/dual_ast/kernel.rs`, `client/client-core/src/undo_stack.rs`

- **3 層 ID の永続化移行テスト** `0`（GPT）
  > 保存用 ID を不変とし現行 `u32` を互換 adapter 越しに運ぶ小 fixture を用意する。
  > 対象ファイル: `client/shared-sim/src/ids.rs`

## 技術評価層 — ホストユーザー端末

### client/host-server ・ client/app ・ client/client-core

- **Desktop / XR 共通ツール状態の `client-core` 切り出しと WASM ブラウザ最小 adapter** `0`（Opus / GPT）
  > Gizmo・Lens・ラジアル・両手操作の状態機械を `client-core` へ寄せ、モノリス解消と WASM/Quest 展開を同時に進める。`Clock`/`SpaceTransport` の最小ブラウザ adapter で編集ロジックを検証する。
  > 対象ファイル: `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/xr/core.rs`, `client/client-core/src/`

- **高 RTT 共同編集・引継ぎの一連シナリオ計測と、参加者一覧からの co-editor / kick UI** `0`（Opus / GPT）
  > 2 人同時編集・Save・Late Join を跨ぐ移譲の観察と、Room の参加者一覧からの権限付与・kick 操作。
  > 対象ファイル: `client/app/src/system_ui/dash/room.rs`, `client/host-server/src/host_loop.rs`

- **（継続）make-before-break 交代・AEC/ML ノイズ抑制・`interp.wgsl` 実ディスパッチ・Windows コード署名と来歴証明（SLSA）** `0`（Opus / GPT）
  > 前回からの持ち越し + 供給網検証。

## 技術評価層 — 転送・公開エッジ / Optional Profile

- **名前空間別の配信予算可視化・mTLS 部屋束縛・BillingProvider / market-server（BSL-1.1）** `0`（Opus / GPT）
  > Relay 単位の CCU/帯域集計と ACL 差分機械比較。Optional Profile はディレクトリ未設置のため対象外。
  > 対象ファイル: `relay-server/`, `relay-agent/`

## 横断評価層

### テスト・DX・全体設計

- **PR テンプレートに「`architecture/` 更新 or 不要の理由」欄を設け、`code-review.mdc` の確認項目にする** `0`（Opus）
  > W2 の再発防止。まず `trust-boundary.md` に「編集 op × 発行者 × 検証箇所 × 失敗時の挙動」表を足す。
  > 対象ファイル: `.github/pull_request_template.md`, `.cursor/rules/code-review.mdc`, `.workspace/0_doc/architecture/trust-boundary.md`

- **Windows ランナーでの週次 `cargo test -p client`、巨大ファイル & `allow(dead_code)` 件数の CI 出力、性能基準点（p95）固定** `0`（Opus / GPT）
  > OS 依存の並行テスト差（W8）と構造負債（W5/W10）の早期可視化、COW/Material/60Hz/音声遅延の基準点固定。
  > 対象ファイル: `.github/workflows/rust-ci.yml`, `.github/workflows/windows-release.yml`, `.scripts/ci.sh`

---

**提案合計: 0点**
