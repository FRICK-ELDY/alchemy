---
id: s-1050
slug: material-dynamic-params-and-inspector-ui
status: planned
area: [protocol, shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-1049]
---

# s-1050 — `Material` 動的パラメータオーバーライドと `SpatialLens` Inspector 自動 UI 生成

> 対応 Issue: [#1050](https://github.com/FRICK-ELDY/alchemy/issues/1050)

**届ける結果（体感 1 文）:** `Material` が参照先 `ShaderRoot` の `param` / `tex` 宣言に応じてオーバーライド値を保持し、`SpatialLens` Inspector に自動生成されたスライダー・色・テクスチャ参照を操作しても PSO 再ビルドなしで即座に見た目へ反映できる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 11）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `Material` 帯域（`100..=199`）に型付き動的パラメータオーバーライド用フィールド（正規化バイナリパック＋サイズ上限・非有限値 fail-closed 検証）を追加し、参照先 `ShaderRoot` の `ShaderParamSchema` と照合して `ShaderUniformLayout` 準拠の GPU 動的 Uniform バッファへ詰める | Shader テキスト編集面 UI（[s-1051](s-1051-shader-dsl-scene-diff-apply.md)） |
| `client/app/src/spatial_lens/` が参照先シェーダーの `ShaderParamSchema` から `Float` / `Color` / `Vec4` / `Texture2D ComponentRef` の行を動的生成し、既存のスクラブ（`InspectorDraft`）＋離し確定（署名付き `EditSetField`）と `s-905` 参照グラブで編集できる | カスタム UI レイアウト DSL やシェーダー専用カラーホイールモーダル |
| パラメータ値の変更（committed / pending / draft）時は Uniform バッファ書き込み（`queue.write_buffer`）のみを実行し、PSO 再ビルド回数が 0 であることを保証する。参照先シェーダーから消えたパラメータキーは無視（fail-closed）し、新規追加されたパラメータはシェーダー既定値へフォールバックする | 複数マテリアル間でのパラメータ一括同期マクロ |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`known.rs` に動的パラメータオーバーライドフィールドが登録され、最大バイト数・不正フォーマット・非有限値の fail-closed 検証テストが緑
- [ ] `client/shared-sim/src/shader_ast/` に動的オーバーライドパックの決定論的エンコード／デコード・スキーマ照合・未知キー無視／欠損キー既定値フォールバックの単体テストが緑
- [ ] `client/app/src/material/` でカスタムシェーダーパラメータのスクラブ更新が Uniform バッファのみ更新し、PSO ビルドカウンタが増えないことを検証するテストが緑
- [ ] `client/app/src/spatial_lens/` で参照先 `ShaderRoot` の `param` / `tex` 宣言から動的 Inspector 行が生成され、スクラブ／Commit／`s-905` テクスチャ参照バインドが動作するテストが緑
- [ ] `architecture/current/07_protocol.md`・`10_client_app.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/known.rs`
- `client/shared-sim/src/scene_store/components/assets/materials/pbs_metallic.rs` · `client/shared-sim/src/shader_ast/`
- `client/app/src/material/` · `client/app/src/spatial_lens/{property_schema/,extract/,inspector_edit/}`
- `client/host-server/src/edit/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md) · [s-1051](s-1051-shader-dsl-scene-diff-apply.md)
