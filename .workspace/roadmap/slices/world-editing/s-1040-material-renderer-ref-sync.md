---
id: s-1040
slug: material-renderer-ref-sync
status: planned
area: [client, docs]
surface: [desktop, vr]
---

# s-1040 — `MaterialTableCpu` の `MeshRenderer.Material` クロスエンティティ参照解決統合

> 対応 Issue: [#1040](https://github.com/FRICK-ELDY/alchemy/issues/1040)

**届ける結果（体感 1 文）:** 複数の Entity が `MeshRenderer.Material` で別 Entity の共有 `Material` コンポーネントを参照しても、描画と Inspector のリアルタイムスクラブが全参照先へ正しく同期反映される。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/material/mod.rs` の `MaterialTableCpu::sync_from_scene_with_overrides` が、`entity_renderer_view` と同じ優先規則（各ライブ Entity の最初の有効 `MeshRenderer` の `MESH_RENDERER_MATERIAL` 参照を最優先、無効／別ロール／デタッチ済み対象は fail-closed）で共有 `Material` を解決する | 1 メッシュに対する複数マテリアルスロット配列（submesh 単位のマテリアル切替） |
| 共有 `Material` コンポーネントの committed 値・`PendingEditOverlay`・`InspectorDraft`・Ring 2 volatile emissive オーバーライドが、参照元 Entity 自身ではなく `Material` 所有者 `(mat_owner, mat_cid)` キーで正しく解決され、全参照先 Entity へ即座に反映される | 新規 `ComponentRole::Shader` や `ShaderRoot` 参照（[s-1041](s-1041-shader-role-and-root-ref.md)） |
| `MeshRenderer` を持たない既存テスト／レガシー直接アタッチ Entity の後方互換（同一 Entity 最大 `ComponentId` 勝ち）と、定常フレームでのゼロアロケーション・スナップショットキャッシュ（未変更時のリビルドスキップ）を維持する | `Material` の新フィールド追加や Toon パラメータ拡張（[s-1043](s-1043-liltoon-material-core-lighting.md)） |

## 完了条件

- [ ] `MaterialTableCpu` が再利用スクラッチバッファ（`scratch_winning` / `scratch_renderer_seen` / `scratch_owners`）を用いて `MeshRenderer.Material` のクロスエンティティ `ComponentRef` を解決し、定常フレームで不要な再構築・ヒープ確保を行わない
- [ ] 複数 Entity が別 Entity の共有 `Material` を参照し、committed・pending・draft・volatile emissive 変更が全参照先へ反映される単体テストが緑
- [ ] 共有 `Material` の無効化・デタッチ・誤ロール参照（`BoxMesh` 等）・複数 `MeshRenderer` 共存（最小 `ComponentId` 勝ち）が fail-closed で動作する単体テストが緑
- [ ] 既存の `s18_*` / `s24_*` マテリアルテストがすべて後方互換で通る
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/material/{mod.rs,tests.rs}`
- `client/app/src/scene/gpu/draw_prepare.rs`（参照整合確認）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1041](s-1041-shader-role-and-root-ref.md)
