# Alchemy — プラス点統合一覧（まとめ / 2026-12-12）

> 評価対象: `main` `460f83b`。第2評価者 [GPT-6.2 Sol](gpt/gpt-specific-strengths-2026-12-12.md) の検証済み基盤点（+117）を土台とし、第1評価者 [Opus 5.5](opus/opus-specific-strengths-2026-12-12.md)（+601、継続項目再掲込み）の新規項目のうち GPT が重ねていないものを加算して採用点とした（合計 **+138**）。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

---

## 技術評価層 — 運営側コア

### auth-server（+11）

- **アカウント・RS256/JWKS・ToS 再同意・durable outbox・HTTP 入口分離（GPT 基盤）** `+11`
  > ID 正本を auth に閉じ、Argon2id・`kid` ローテーション・Refresh ファミリー回転・ToS トランザクション・社会グラフ outbox・公開/認証/S2S の分離を維持。当日 200 tests PASS。
  > 対象ファイル: `auth-server/lib/auth/`, `auth-server/lib/auth_web/`

### assets-server（+14）

- **CAS/Quota 予約確定分離・先認可後バックエンド選択・Spatial VCS & Origin Cert・ローカル読取 404/503 分離（GPT 基盤）** `+12`
  > BLAKE3 CAS と所有者 Quota の競合分離、BlobGrant/PlaceRead/RepoRead による先認可、読取 I/O 障害の 503 分離。当日 261 tests PASS。
  > 対象ファイル: `assets-server/lib/assets/`, `assets-server/lib/assets_web/`

- **Prefab v2 サブツリー保存と各軸の上限設定（Opus 新規・S13）** `+2`
  > `@schema_version_v2` でノード・コンポーネント・プロパティのサブツリーを保存しつつ、ノード 64 / コンポーネント 256 / プロパティ 32 の上限と v1 後方互換・非有限 TRS 拒否を維持。
  > 対象ファイル: `assets-server/lib/assets/prefab/payload.ex`

### world-server（+17）

- **Room/Allocation Token 分離・kick/lease/鍵世代の原子整合・Save 検証（コンポーネント全置換・duplicate 出所検査）・音声通報帰属と墓標再試行（GPT 基盤・Opus 合意）** `+17`
  > Pure Elixir の門番責務を徹底。S5/S8 のコンポーネント全置換、S12 の duplicate 出所検査（`source_pool` 照合）、通報クリップの tombstone + CAS 再試行を実装。当日 450 tests PASS。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex`, `world-server/lib/world/moderation/voice_reports.ex`, `world-server/lib/world/rooms/room_key.ex`

## 技術評価層 — 共通契約層

### protocol/（+15）

- **責務分離・暗号/デコード上限・Rust/OTP 音声署名正規バイト・Snapshot/差分分離（GPT 基盤）** `+10`
  > スーパープロジェクト直下の Protobuf 正本と Rust/Elixir 間の音声署名ベクタ照合。当日 188 tests PASS。
  > 対象ファイル: `protocol/proto/`, `protocol/src/`

- **編集ワイヤの 12 op 化 + 原子バッチと受信 DoS 上限の同時追加（Opus 新規・S5〜S17）** `+3`
  > `edit.proto` の 12 op・1 署名バッチ拡張と同時に、`decode_limits.rs` へノード・コンポーネント・プロパティ・`op_chain_hash` 32B 固定・`visual_overrides`・`dual_ast_states` の上限を追加。
  > 対象ファイル: `protocol/proto/edit.proto`, `protocol/src/decode_limits.rs`

- **EditCommit の 32B `op_chain_hash` と増分 catchup（Opus 新規・S16・前回提案の実装）** `+2`
  > 受理コミットごとの連鎖ハッシュ先端と署名付き増分 catchup により、欠落時に全量 snapshot へ戻らず差分検証で追いつける土台を構築。
  > 対象ファイル: `protocol/proto/edit.proto:230-260`, `client/shared-sim/src/scene_store/op_chain.rs`

### client/shared-sim・client/client-core（+17）

- **SoA/SparseSet/LBVH・`WireToLocal` 3 層帯・COW & 種別インデックス・Dual-AST Ring 1/2 型分離・ComponentId 採番・SimPatch 結線（GPT 基盤）** `+14`
  > 疎な外部 ID と密な実行データの分離、S17 COW、S20/S28 Dual-AST の tick 予算と Ring 1（永続）/ Ring 2（揮発）出力の型強制、S19 ComponentId 採番。
  > 対象ファイル: `client/shared-sim/src/`

- **Dual-AST の厳格な不変条件テスト・サブツリー複製リマッパ・`client-core` の `#![forbid(unsafe_code)]` & wasm32 CI ゲート（Opus 新規・S11/S21/S27/S28）** `+3`
  > 「600 tick 回して Ring 1 効果 0 件」のテスト固定、複製時の EntityRef/ComponentRef 純関数リマップ、`alchemy-client-core` の OS/ネットワーク非依存化と `wasm32-unknown-unknown` release ビルド CI ゲート。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel.rs`, `client/shared-sim/src/scene_store/duplicate.rs`, `client/client-core/src/lib.rs`, `.github/workflows/rust-ci.yml:172-192`

## 技術評価層 — ホストユーザー端末

### client/host-server（+12）

- **入室証明と連続 Intent 分離・60/30Hz 物理/配信分離・単一ロック下の RBAC/保護ロック/サブツリー ACL・PlannedHandoverBundle（GPT 基盤・Opus 合意）** `+12`
  > `edit.rs` で Privileged/co-editor・`SCENE_FLAG_LOCKED`・`EDIT_SCOPE_OWNER_SUB` を単一台帳ロック下で全 op（バッチ含む）に適用し、循環を fail-closed。Dual-AST の Ring 1 出力を host 署名つき EditCommit に乗せる設計も一貫。
  > 対象ファイル: `client/host-server/src/edit.rs`, `client/host-server/src/host_loop.rs`, `client/host-server/src/sim_state.rs`

### client/app（+27）

- **補間・GPU 描画・XR・音声安全帯・HostSupervisor・`client-core` 抽出（GPT 基盤）** `+19`
  > Desktop/OpenXR の抽象化、音声 DSP/リング/バス/未成年遮蔽、Per-Entity Material、HostSupervisor によるプロセス分離。
  > 対象ファイル: `client/app/src/`

- **共同 Undo/Redo の 32 バイト CAS 前提条件（Opus 新規・S9/S13/S24）** `+3`
  > 「現在値が自分の書いた値と一致するときだけ戻す」を 32B ハッシュで判定し、他人の上書きを巻き戻さない選択的 Undo を構造操作まで実装。
  > 対象ファイル: `client/client-core/src/undo_stack.rs`, `client/app/src/spatial_lens/`

- **PBS（Cook-Torrance GGX）/ Toon / ACES トーンマップと動的 Uniform プール（Opus 新規・R1/S18/S23）** `+3`
  > リニア色空間・ACES・GGX・Toon アウトラインを実装し、S23 で 16 体描画上限を動的 Uniform プールへ置換・`draw_world` から `shared.world` ロックを除去。
  > 対象ファイル: `client/app/src/material.rs`, `client/app/src/scene/gpu.rs`

- **Gizmo / 両手操作の純ロジックコア（Opus 新規・S14）** `+2`
  > Desktop/XR 共通の操作計算を純コアとしてテスト可能に分離。
  > 対象ファイル: `client/app/src/spatial_lens/`

## 技術評価層 — 転送・公開エッジ

### relay-server / relay-agent / edge（+9）

- **role CN ACL・独立 mTLS 証明書発行（OpenSSL 3.4+ 起動時検査）・Cloudflare Tunnel（GPT 基盤・Opus 合意）** `+9`
  > zenohd が JWT を読まない境界、relay-agent の独立プロセス運用と起動時 OpenSSL 版ゲート（46 tests PASS）、ポート開放ゼロの edge 構成。
  > 対象ファイル: `relay-server/`, `relay-agent/src/`, `edge/`

## 横断評価層

### テスト・可観測性・DX・セキュリティ・全体設計（+16）

- **多層テスト・観測・配布 ZIP・現行地図と音声帯反映・PR 経由の規律（GPT 基盤）** `+13`
  > クレート単体・サービス HTTP/DB・共通 fixture・Compose E2E の多層構成、45 本すべて PR 経由マージ、前回改善計画 P1/P2 の高い完遂率。
  > 対象ファイル: `.github/workflows/`, `.scripts/ci.sh`, `.workspace/0_doc/architecture/current/`

- **音声 E2E の切断・鍵 epoch・ToS・負荷記録拡張とクライアント約 2,076 テストへの厚み（Opus 新規）** `+3`
  > 否定系テストの厚みを維持しつつ、音声 E2E・wasm32 ゲートまで拡張。
  > 対象ファイル: `.github/workflows/voice-load-e2e.yml`, `client/`

---

**採用プラス合計: +138点**
