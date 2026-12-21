# Alchemy — プラス点統合一覧（まとめ / 2026-12-22）

> 評価対象: `main` `5054ae31`（#937 マージ直後）。第1評価者 [Opus 5.5](opus/opus-specific-strengths-2026-12-22.md)（+657）と第2評価者（第2系統・grok-4.7-high 代替）[強み](gpt/gpt-specific-strengths-2026-12-22.md)（+154）の独立評価を統合した。第2系統 の検証済み基盤（+154）をベースに、Opus が独自に評価した非重複の新規項目（+17）を加算し **+171** を採用した。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSS と比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

---

## 技術評価層 — 運営側コア

### auth-server（+11）

- **アカウントと実行サービスの分離・RS256/JWKS・ToS 再同意と social outbox・HTTP 入口分離** `+11`
  > ID・資格情報（Argon2id）と空間/CAS の完全分離、refresh ローテと失効、同一トランザクション outbox、公開/認証/S2S の Plug 分離を維持。ローカル Docker CI 205 tests / `hex.audit` 緑。
  > 対象ファイル: `auth-server/lib/auth/`, `auth-server/lib/auth_web/router.ex`

### assets-server（+12）

- **BLAKE3 CAS と所有者別 Quota 予約確定・認可先行の local/S3 302 分岐・Spatial VCS と Origin Cert・I/O 503 分離** `+12`
  > 並行 PUT 安全性、`application/octet-stream` + nosniff、404 と 503 + `Retry-After` の分離を維持。ローカル Docker CI 261 tests / `hex.audit` 緑。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex`, `assets-server/lib/assets/vcs/`, `assets-server/lib/assets_web/controllers/blob_controller.ex`

### world-server（+20）

- **Room/Allocation Token 分離・kick/lease/鍵世代 CAS・権限ベース Save（`verify_ripple(:save)`）・音声通報と PUT 前 `put_pending` 墓標・Web Guest WT ticket** `+19`
  > P1-2 で Save 破壊拒否を `DefaultRippleEngine` 経由の権限規則へ移行し、W12 の PUT 前墓標で DB 同時喪失時の削除義務も永続化。WT ticket は `aud` を Gateway URI に束縛し、共有テストベクタで Rust 側と一致させた。
  > 対象ファイル: `world-server/lib/world/rooms/scene/save.ex`, `world-server/lib/world/verifier/default_ripple_engine.ex`, `world-server/lib/world/moderation/voice_reports/intake.ex`, `world-server/lib/world/wt_ticket.ex`

- **連合アセット URI（`alch://`）の共有ベクタ検証（Opus 非重複）** `+1`
  > ポート・IP リテラル・予約 TLD・`%`/`?`/`#`/`@` を入口で拒否し、`protocol/testdata/asset_uri_vectors.json` で Rust と正規形を一致させている。
  > 対象ファイル: `world-server/lib/world/asset_uri.ex`, `protocol/src/asset_uri.rs`

## 技術評価層 — 共通契約層

### protocol/（+16）

- **ワイヤ契約 SSoT・`#![forbid(unsafe_code)]`・音声署名ベクタ・PIN 互換 golden CI・FlatBuffers `FrameDelta` 外側署名ゼロコピー検証** `+16`
  > `PROTOCOL_PIN` を `0.30.0-s899` へ更新し `render_frame_pin_compat` を CI 固定。`FrameDelta` は `[host_sig(64B) || "ALCHFD01" || fb_payload]` を長さ → ドメイン → Ed25519 `verify_strict` → `"ALFD"` → 上限つき Verifier の順で検証し、未検証バイトを読まない。ローカル `cargo test` 226+ tests 緑。
  > 対象ファイル: `protocol/src/frame_tick.rs`, `protocol/tests/render_frame_pin_compat.rs`, `protocol/src/frame_delta/`

### client/shared-sim・client-core（+22）

- **SoA/SparseSet/LBVH・COW SceneStore・Dual-AST Ring 1/2 分離・Formula 型付き 2 レーン SoA/CSR カーネル（定常 tick 確保ゼロ）・AVBD 既定剛体ソルバー・Component 役割レジストリ** `+22`
  > Formula カーネルは Dataflow / Impulse を SoA 命令列と CSR 隣接表へコンパイルし、定常 tick のヒープ確保 0 回を計数アロケータテストで保証。剛体ソルバーを AVBD 既定へ移行し、Rapier は比較用 feature 内に閉じた。
  > 対象ファイル: `client/shared-sim/src/dual_ast/`, `client/shared-sim/src/rigid_solver/avbd/`, `client/shared-sim/src/scene_store/`

## 技術評価層 — ホストユーザー端末

### client/host-server（+16）

- **編集ゲート・snapshot tip キャッシュとロック外 COW / トークンバケット・fail-closed handover 検疫・`OverlayResyncTracker`・60/30Hz 分離** `+16`
  > 前回 P1-1（snapshot 増幅）・P1-4（handover 検疫）・W13（overlay 未収束追跡）をいずれも設計どおり閉じた。
  > 対象ファイル: `client/host-server/src/snapshot_query.rs`, `client/host-server/src/sim_state/quarantine.rs`, `client/host-server/src/metrics/overlay_resync.rs`

### client/app（web-guest・HostSupervisor 含む）（+31）

- **補間・Spatial Lens（Hierarchy 検索結線）・Formula 3D インスタンシング＆ベジェワイヤー描画・Web Guest（RAM 内 `session_sk` / PoP）・Dev Tool Desktop MVP・DashState 型分離** `+28`
  > ブラウザ参加（web-guest）で秘密鍵を RAM に閉じたまま Gateway へ PoP のみを渡す設計、Dual Editor のゼロ SubSlot インスタンシング描画、DashState の境界分離を達成。
  > 対象ファイル: `client/web-guest/`, `client/app/src/dual_editor/`, `client/app/src/dev_tool/`, `client/app/src/system_ui/dash/`

- **コンポーネント駆動 UI フレームワーク UIX（`world_ui` Wave 1〜5）（Opus 非重複）** `+3`
  > Context Radial をはじめとする空間 UI をコンポーネント駆動・レイアウト計算分離へ移行し始めた。
  > 対象ファイル: `client/app/src/world_ui/`, `client/ui-core/`, `client/ui-text/`

## 技術評価層 — 転送・公開エッジ

### relay-server / relay-agent / wt-gateway / edge（+15）

- **role CN ACL・WT allocate（案 A′）・`wt-gateway` 新設（1-RTT 認証・認証前バイト破棄・PoP）・Cloudflare Tunnel** `+15`
  > `wt-gateway`（Apache-2.0）を新設し、部屋権威（world）と拠点 CA（relay-agent）とデータ面中継を分離したままブラウザ参加経路を成立させた。`relay-agent` 55 tests、`wt-gateway` 59 tests 緑。
  > 対象ファイル: `wt-gateway/src/`, `relay-agent/src/`, `relay-server/`, `edge/`

## 横断評価層

### テスト・保守性・DX・プロジェクト全体設計（+28）

第2系統 系統の横断 +15 を基礎に、Opus 第1評価者の新規横断項目のうち 第2系統 側に明示されていないものを加算した（500 行分割・日次監査は 第2系統 側に含まれるため重複計上しない）。

- **CI の層・3 サービス `mix hex.audit` 緑・日次監査・500 行分割の CI 化・テスト基盤（第2系統 基盤）** `+15`
  > 検証済みの横断基盤。詳細は第2系統の [強み](gpt/gpt-specific-strengths-2026-12-22.md) を参照。

- **Windows 全件 `cargo test` 2,482 件緑化（Opus 新規）** `+2`
  > `RememberClearEpoch` の thread-local 注入化により、Windows ローカルで `client` ワークスペースの全件テストが 0 failed。前回の OS 依存の赤が消えた。
  > 対象ファイル: `client/app/src/prefs/operator/vault_sync.rs`
- **PR 衛生 CI（PR 本文の `architecture/` 欄と実差分の一致・スライス frontmatter・ライセンス階層・500 行規則を 1 本で検査）（Opus 新規）** `+2`
  > 「規則はあるが守られたか確かめる手段が無い」状態を、テンプレートだけでなく機械検査まで進めた。
  > 対象ファイル: `.scripts/check-pr-hygiene.sh`, `.github/workflows/ci-gate.yml`, `.github/pull_request_template.md`
- **WebTransport 経路の compose E2E 3 本固定（auth+world / 本番相当 Gateway / zenoh push）（Opus 新規）** `+2`
  > ブラウザ参加の経路を単体テストだけでなく実サービスを立てた E2E で `main` に乗せている。
  > 対象ファイル: `.github/workflows/wt-auth-world-compose.yml`, `.github/workflows/wt-prod-gateway-compose.yml`, `.github/workflows/wt-zenoh-push-compose.yml`
- **Docs ワークフロー（ExDoc / rustdoc の保証・非保証をそのまま公開）（Opus 新規）** `+2`
  > `@moduledoc` / `//!` に書いた保証・非保証を読める文書として出し、`main` で緑。
  > 対象ファイル: `.github/workflows/docs.yml`
- **集約ゲート `ci-gate` を ruleset の必須チェックに（Opus 新規）** `+1`
  > 個別ワークフローのパスフィルタと必須チェックの食い違いを、集約ジョブ 1 本で解消。
  > 対象ファイル: `.github/workflows/ci-gate.yml`
- **「確保ゼロ」を計数アロケータで assert するテストの型（Opus 新規）** `+1`
  > 性能の不変条件を、ベンチの数字ではなく合否のあるテストにした。
  > 対象ファイル: `client/shared-sim/tests/formula_kernel_alloc.rs`
- **worktree・スライス投入・PR キューのスクリプトと Issue フォーム（Opus 新規）** `+1`
  > 並行作業の手順を定型化。
  > 対象ファイル: `.scripts/`, `.github/ISSUE_TEMPLATE/`
- **新規依存に人の承認日を `Cargo.toml` コメントで残す（Opus 新規）** `+1`
  > `guardrails.mdc` の「依存追加は人に回す」が守られた証跡。
  > 対象ファイル: `protocol/Cargo.toml`, `client/Cargo.toml`, `wt-gateway/Cargo.toml`
- **頻出レビュー指摘の学習ログ `review-lessons.mdc` と卒業運用（Opus 新規）** `+1`
  > レビューの知見をルールに戻し、機械化したら消す循環を明文化。
  > 対象ファイル: `.cursor/rules/review-lessons.mdc`

---

**採用プラス合計: +171点**（うち 第2系統 基盤 +154、Opus 新規非重複 +17）
