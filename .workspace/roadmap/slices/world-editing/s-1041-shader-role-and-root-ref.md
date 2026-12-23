---
id: s-1041
slug: shader-role-and-root-ref
status: planned
area: [protocol, shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-1040]
---

# s-1041 — `ComponentRole::Shader` と `ShaderRoot` 参照契約（`Material.Shader` ComponentRef）

> 対応 Issue: [#1041](https://github.com/FRICK-ELDY/alchemy/issues/1041)

**届ける結果（体感 1 文）:** 独立した `ShaderRoot` コンポーネント（`ComponentRole::Shader`）を作成し、`Material` コンポーネントの `Shader Ref`（`ComponentRef`）に参照として割り当てるだけで PBS / lilToon / DualAST のシェーダー種別を切り替えられる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentRole::Shader`（`= 11`）を新設し、`protocol/src/edit_field_ids.rs` の帯域規約に従い `ComponentKind::ShaderRoot = 36`（帯域 `3600..=3699`: `SHADER_ROOT_MODE` / `SHADER_ROOT_UNPACKED` / `SHADER_ROOT_SCHEMA_VERSION`）と `Material` 帯域 `MATERIAL_SHADER_REF = 100`（`ComponentRef { accepts: Some(ComponentRole::Shader) }`）を登録する | `ShaderNode` 子 Slot 群・Shader IR・テキスト DSL コンパイル（[s-1047](s-1047-shader-node-and-typed-ir.md)〜[s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md)） |
| `MaterialTableCpu` が `MATERIAL_SHADER_REF` を最優先で解決し、有効な `ShaderRoot` の `Mode`（`0=PBS` / `1=lilToon` / `2=DualAST`）に応じて描画パイプラインをルーティングする（`DualAST` は PSO 生成導入まで安全なフォールバックへルーティング）。`MATERIAL_SHADER_REF == 0` または無効・非ライブ・無効化参照時は既存 `MATERIAL_SHADER` へ fail-closed フォールバックする | マテリアル側の動的パラメータオーバーライド（[s-1050](s-1050-material-dynamic-params-and-inspector-ui.md)） |
| `ShaderRoot` は `Assets / Shaders` カテゴリに表示され、`arena_summary_bit = None`（描画・物理・Grab に干渉しない）。`s-905` の参照グラブで `Material.Shader Ref` へ `ShaderRoot` のみをバインド可能とし、別ロールは fail-closed 拒否する | `ShaderRoot` 自身の 3D 空間 Unpack 描画（[s-1052](s-1052-shader-spatial-node-editor.md)） |
| `host-server` の `EditSetField` / `AttachComponent` / `RoomSnapshot` 検疫で `ShaderRoot` と `MATERIAL_SHADER_REF` の型・範囲・`EDIT_SCENE` 権限を fail-closed 検証する | 既存 `MATERIAL_SHADER` フィールドの削除（後方互換維持） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}` に `MATERIAL_SHADER_REF = 100` と `SHADER_ROOT_*`（`3600..=3602`）が登録され、帯域衝突・未知 ID の fail-closed テストが緑
- [ ] `client/shared-sim/src/scene_store/components/` に `ComponentRole::Shader`、`ShaderMode`、`ShaderAssetView`、`ComponentKind::ShaderRoot = 36` が登録され、`components/tests.rs` と `shader_asset_view` の投影テストが緑
- [ ] `client/app/src/material/` で `MATERIAL_SHADER_REF` 経由の PBS / lilToon 切替、`ShaderRoot` の `Mode` 変更への即時追従、無効化・別ロール参照時の fail-closed フォールバックテストが緑
- [ ] `client/host-server/src/edit/` で `ShaderRoot` の Attach / SetField / `RoomSnapshot` 往復と不正 `schema_version` / 範囲外 `Mode` 拒否テストが緑
- [ ] `architecture/current/07_protocol.md`・`10_client_app.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/components/{roles.rs,catalog.rs,assets/shaders/,assets/materials/pbs_metallic.rs}`
- `client/shared-sim/src/scene_store/projection/asset_views.rs`
- `client/app/src/material/{mod.rs,tests.rs}`
- `client/host-server/src/edit/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1040](s-1040-material-renderer-ref-sync.md) · [s-1043](s-1043-liltoon-material-core-lighting.md) · [s-1047](s-1047-shader-node-and-typed-ir.md)
