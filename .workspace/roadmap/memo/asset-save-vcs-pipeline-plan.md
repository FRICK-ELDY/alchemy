# Alchemy メモ — 制作〜永続化〜流通パイプライン結線計画（Assets 運営照合・Texture2D・Submesh・Room Save・VCS）

* **種別**: `memo/` 設計＆実装分割・検討記録（各スライスの正本は [`../slices/`](../slices/)）
* **日付**: 2026-12-24
* **関連文書**: [`../../0_doc/architecture/current/README.md`](../../0_doc/architecture/current/README.md) · [`../../0_doc/architecture/current/05_assets_server.md`](../../0_doc/architecture/current/05_assets_server.md) · [`../../0_doc/architecture/current/06_world_server.md`](../../0_doc/architecture/current/06_world_server.md) · [`../../0_doc/architecture/current/09_client_workspace.md`](../../0_doc/architecture/current/09_client_workspace.md) · [`../../0_doc/architecture/current/10_client_app.md`](../../0_doc/architecture/current/10_client_app.md) · [`../../0_doc/architecture/current/11_host_server.md`](../../0_doc/architecture/current/11_host_server.md) · [`../../0_doc/architecture/current/12_shared_sim.md`](../../0_doc/architecture/current/12_shared_sim.md) · [`../../0_doc/architecture/trust-boundary.md`](../../0_doc/architecture/trust-boundary.md) · [`../../0_doc/architecture/assets-vcs-draft.md`](../../0_doc/architecture/assets-vcs-draft.md) · [`shader-dual-ast-and-liltoon-plan.md`](shader-dual-ast-and-liltoon-plan.md) · [`federation-identity-plan.md`](federation-identity-plan.md)

---

## 1. 背景と狙い

`architecture/current/` を全体俯瞰すると、単一運営の認証・権限チェーンとクライアント側の表現・オーサリング基盤（41 種の `ComponentKind`、Formula / Shader Dual-AST、`LilToonMaterial` 48 フィールド + VRM/lilToon マッパー、UIX Wave 1〜5、AVBD 剛体物理）が高水準に揃った一方で、**「作って・貼って・保存して・取り出す」一連のパイプラインに 5 箇所の未結線が残っている**。

| 未結線ポイント | 現行コードの実態 | 対応スライス |
|:---|:---|:---|
| **`assets-server` 接続前運営照合** | `assets-server` の `GET /api/v1/operator` は `s-966` で公開済みだが、Client（`api/operator/`）の照合は Auth / World の 2 者止まり | [`s-1101`](../slices/onboarding/s-1101-assets-pre-connect-operator-verification.md) |
| **`Texture2D` 非同期フェッチ → GPU 自動アップロード** | `GpuTextureCache`（`s-1042`）と `LilToonMaterial` 7 スロット（`s-1044`〜`s-1046`）・Dual-AST 8 スロット（`s-1049`）および `host-server` 側の `TEXTURE_2D_ASSET_URI` 正規化・出所検疫は実装済みだが、クライアントのバイナリ非同期フェッチ→GPU アップロード結線（`texture_cache/{gpu,decode,index}.rs` の未結線 `#[allow(dead_code)]` 残存）と、`world-server` の `World.AssetUri` / `PlaceHashes` / Save 検疫および独立 `Texture2D` blob 用 `SpawnTicket` 経路が未接続 | [`s-1102`](../slices/world-editing/s-1102-texture2d-async-fetch-and-gpu-upload.md) |
| **1 メッシュ複数マテリアルスロット（Submesh）** | `mesh/glb_decode.rs` の `load_mesh_from_glb` は先頭メッシュ先頭 primitive のみ抽出し、`MeshRenderer` の参照も単一 `MESH_RENDERER_MATERIAL = 64` 固定 | [`s-1103`](../slices/world-editing/s-1103-multi-material-submesh-slots.md) |
| **Room Save 完全永続復元（S12 完遂）** | `host-server/src/edit/save.rs` が `session_created_nodes`（プロシージャル形状・Empty・Formula・Shader・Material・Texture2D 等）と所有コンポーネントを Save 対象から除外し、`world-server` の `normalize_mesh_entry/1` は 64-hex `blake3` 必須で非 CAS 作成ノードを受けられない。さらに `NODE_NAME` / `NODE_ACTIVE` / `EDIT_SCOPE_OWNER_SUB` および canonical 昇格済みノードの姿勢差分が Save/復元されない | [`s-1104`](../slices/world-editing/s-1104-room-save-component-and-node-persistence.md) |
| **`client/vcs-store` の `client/app` 結線** | `assets-server` の Spatial VCS（`negotiate` / `push` / `promote_prefab` ドメイン関数）と `client/vcs-store`（`x00cd`）は実装済みだが、`client/app` 未リンクのまま孤立しており、Prefab→VcsRepo 昇格の HTTP API と `HttpRemote` のリダイレクト／タイムアウト保護が未整備 | [`s-1105`](../slices/world-editing/s-1105-client-vcs-store-app-integration.md) |

---

## 2. 依存関係とスライス一覧（1 PR = 1 スライス、計 5 スライス）

```mermaid
flowchart TB
  S1["s-1101 #1101<br/>assets-server 含む 3 サービス<br/>接続前運営照合統合"]
  S2["s-1102 #1102<br/>Texture2D 非同期フェッチ＆<br/>GpuTextureCache 結線＋World 検疫・Ticket"]
  S3["s-1103 #1103<br/>1 メッシュ複数マテリアルスロット<br/>（GLB Submesh＋MeshRenderer 配列）"]
  S4["s-1104 #1104<br/>Room Save 永続復元（S12 完遂）<br/>作成ノード・スパース属性・全コンポーネント"]
  S5["s-1105 #1105<br/>client/vcs-store の app 結線と<br/>Spatial VCS 昇格・Commit / Push"]

  S1 --> S5
  S2 --> S4
```

| 順 | 主担当領域 | スライス | Issue | 目的 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | `onboarding` | [s-1101](../slices/onboarding/s-1101-assets-pre-connect-operator-verification.md) | [#1101](https://github.com/FRICK-ELDY/alchemy/issues/1101) | `assets-server` を含む 3 サービス接続前運営照合（Auth / World / Assets）の統合 | s-966, s-993 |
| 2 | `world-editing` | [s-1102](../slices/world-editing/s-1102-texture2d-async-fetch-and-gpu-upload.md) | [#1102](https://github.com/FRICK-ELDY/alchemy/issues/1102) | `Texture2D` 非同期フェッチ・`GpuTextureCache` 自動アップロード結線と World `PlaceHashes`/Save 検疫・Ticket 統合 | s-814, s-1042, s-1044, s-1049 |
| 3 | `world-editing` | [s-1103](../slices/world-editing/s-1103-multi-material-submesh-slots.md) | [#1103](https://github.com/FRICK-ELDY/alchemy/issues/1103) | 1 メッシュ複数マテリアルスロット（GLB Submesh 分割と `MeshRenderer` 配列参照） | s-1040, s-1044, s-1046, s-1053 |
| 4 | `world-editing` | [s-1104](../slices/world-editing/s-1104-room-save-component-and-node-persistence.md) | [#1104](https://github.com/FRICK-ELDY/alchemy/issues/1104) | Room Save 永続復元（S12 完遂：セッション作成ノード・スパース属性・全コンポーネントの完全往復） | s-788, s-814, s-1102 |
| 5 | `world-editing` | [s-1105](../slices/world-editing/s-1105-client-vcs-store-app-integration.md) | [#1105](https://github.com/FRICK-ELDY/alchemy/issues/1105) | `client/vcs-store` の `client/app` 結線と Spatial VCS 昇格・Commit / Push ワークフロー | x00cd, x00ce, s-1101 |

---

## 3. 設計判断・セキュリティ＆ライセンス境界

1. **永続停止とランタイム停止ゲートの分離（`s-1101`）**:
   - `OperatorMismatchRecord`（`auth_url` キーの永続 halt）と `AffiliationState::OperatorMismatch` は保存済み運営 ID との所属矛盾（`SavedOperatorDisagree`）専用に維持し、サービス間不一致（`assets_url` のみ別運営・`3xx`・未知 `schema_version`）による Assets 向け Bearer 送信抑止は `SharedState` 側のランタイムゲート（`(auth_url, world_url, assets_url)` 世代付き）へ分離する。これにより `assets_url` 修正後に `auth_url` の永続停止が残留する誤動作と、逆に `assets_url` 単独不一致で Bearer が素通りする抜け穴の双方を防ぐ。
2. **所有権ロンダリング防止と独立 `Texture2D` `SpawnTicket` 経路（`s-1102` / `s-1104`）**:
   - `s-814` の fail-closed 検疫（`World.AssetUri` 正規化・`World.PlaceHashes.from_scene/1` 抽出・Save 時の部屋既出／チケット済み `blake3` 照合・`client` の未知外部 authority 拒否）を `Texture2D`（`kind = 38`, `prop_key = 3800`）へ対称適用する。
   - 3D メッシュの `SceneEntry.blake3` に載らない独立 PNG 等の `Texture2D` blob を新規導入・Save できるよう、`host-server`（`prefab_ticket` 検証済み資産チケットの保持）→ `world-server` Room Save（`asset_tickets` での `World.SpawnTicket` 検証・`allowed_room_blake3s` 合流）の明示的なチケット経路を通し、所有権検証を一切緩めずに新規テクスチャ導入を成立させる。
   - `s-1104` で非 CAS の `session_created_nodes` を Room Save へ通す際、既存の CAS `spawns`（`SpawnTicket` 必須・64-hex `blake3` 必須）契約は不変とする。非 CAS 作成ノードは専用パッチ群（`created_nodes`）へ分離して非空 `blake3` を fail-closed 拒否し、同時に `NODE_NAME`・`NODE_ACTIVE`・`EDIT_SCOPE_OWNER_SUB`（S22 部分 ACL）および canonical ノードの姿勢差分も永続化して Save→ColdStart 間の機能・セキュリティ退行を防ぐ。
3. **揮発セッション UI パネルの Save 非汚染（`s-1104`）**:
   - `ContextRadialRoot`（`kind = 30`）・`SceneInspector`（`kind = 29`）・`NodeBrowser`（`kind = 41`）とその配下サブツリーは `host-server` の Save 抽出と `world-server` の Save 検証の双方で永続対象から除外する。
4. **層間契約・参照リマップ・後方互換（`s-1103`）**:
   - `MeshRenderer` の複数マテリアルスロット参照は `k = 7` の新帯域（`MESH_RENDERER_MATERIALS = 700`）へ登録して凍結帯域 `MESH_RENDERER_MATERIAL = 64` との後方互換・`PROTOCOL_PIN` 非バンプを維持する。
   - `shared-sim` には描画層固有型（`Pbs(0)` 等）を持ち込まず、`s-734` の非描画契約（有効 `Material` 参照が 0 件なら `None`）と `duplicate/remap.rs` での配列要素単位 `ComponentRef` リマップを保証する。
5. **マルチライセンス・依存管理・500 行二層分割（全スライス）**:
   - `protocol/`（`s-1103`）は `Apache-2.0`、`client/`・`world-server/`・`assets-server/` は `MPL-2.0` を維持し、Proprietary 検疫ロジックは混入しない。
   - **新規の外部依存パッケージ（Cargo / Hex）は追加しない**。`s-1105` で追加する `alchemy-vcs-store` は同一 Cargo workspace 内・同一 `MPL-2.0` 階層の既存クレート（`client/Cargo.toml` の `[workspace.dependencies]` に `alchemy-vcs-store = { path = "vcs-store" }` を登録し `client/app/Cargo.toml` から `{ workspace = true }` 参照）である。
   - `s-1103` 等の 500 行上限近傍ファイル（`material/cpu.rs`・`draw_prepare.rs`・`glb_decode.rs`・`primitives.rs`）は機能追加前に責務単位で二層分割し、`check-pr-hygiene.sh` 500 行ルールを遵守する。

---

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。
