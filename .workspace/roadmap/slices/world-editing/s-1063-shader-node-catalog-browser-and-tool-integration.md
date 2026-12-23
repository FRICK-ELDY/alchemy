---
id: s-1063
slug: shader-node-catalog-browser-and-tool-integration
status: planned
area: [shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1060, s-1062, s-1047, s-1051, s-1052]
---

# s-1063 — `ShaderNode` の共通 `NodeCatalog`・`NodeBrowser`・`FluxTool`・コードエディタ統合

> 対応 Issue: [#1063](https://github.com/FRICK-ELDY/alchemy/issues/1063)

**届ける結果（体感 1 文）:** `NodeBrowser` の `Shader` タブからシェーダーノード（パラメータ・テクスチャサンプル・lilToon/PBS ブロック等）を取り出して `FluxTool` で `ShaderRoot` 空間へ配置・結線でき、共通コードエディタで Shader DSL とリアルタイム相互編集できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 8）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `s-1047` の全 `ShaderNode` 種別（`ParamFloat`/`ParamColor`/`ParamVec4`/`ParamTexture`・`Const`・`Uv0`/`WorldNormal`/`ViewDir`/`WorldPos`・算術/数学・`SampleTex2D`・`ToonRamp`/`RimLight`/`MatCap`/`PbrLighting`・`SurfaceOut`）を `NodeCatalog` の `NodeDomain::Shader` へ登録し、カテゴリ階層・ポート型・DSL シンボル・スターターテンプレートを提供する | 新規 WGSL 機能や GPU パイプライン拡張（[s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md) の契約を維持） |
| `NodeBrowser` の `Shader` タブから選択したノードを `FluxTool` で空間へスポーンする際、`ShaderRoot` 配下に `ShaderNode` 子 Slot として配置する。`Packing Root` が `FormulaRoot` などドメイン不一致の親のときは、誤混入を行わず fail-closed で拒否する（新規 `ShaderRoot` の自動生成は行わない）。`FluxTool` のワイヤー切断・Input 引き出し・`Texture2D` 参照ドロップからの `ParamTexture` 生成にも対応する | ノードカード上のリアルタイム GPU シェーダーサムネイル描画（`s-1052` と同じく非保証） |
| `s-1051` の Shader テキスト編集面を `code_editor`（`s-1061`）へ統合し、Shader DSL の構文ハイライト・診断行ジャンプ・`NodeCatalog`（`NodeDomain::Shader`）連動補完と、3D Shader ノード編集の即時相互反映を保証する | 任意の生 WGSL 埋め込みやサンドボックス予算検証（`MAX_SHADER_NODES` / `MAX_SHADER_SAMPLES` 等）の緩和 |

## 完了条件

- [ ] `client/shared-sim/src/node_catalog/` に全 `ShaderOp` が漏れなく登録され、`NodeDomain::Formula` と `NodeDomain::Shader` の分離検索・カテゴリ階層・補完クエリの単体テストが緑
- [ ] `NodeBrowser` の `Shader` タブ → `FluxTool` スポーンで `ShaderRoot` 配下へ `ShaderNode` が生成され、`FormulaRoot` への誤混入（ドメイン不一致）が fail-closed 拒否されるテストが緑
- [ ] `FluxTool` で `ShaderNode` 間のワイヤー切断・入力ポートからの `Const` 引き出し・`Texture2D` 参照グラブからの `ParamTexture` 生成が動作する単体テストが緑
- [ ] 共通 `code_editor` で `ShaderRoot` の Shader DSL がハイライト・診断ジャンプ・補完付きで編集でき、3D Shader ノード追加／結線とテキスト面が相互一致する統合テストが緑
- [ ] `architecture/current/{10_client_app.md,12_shared_sim.md}` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/node_catalog/`（`shader.rs` 追加・`mod.rs` / `query.rs` 結線）
- `client/shared-sim/src/shader_ast/`
- `client/app/src/node_browser/`
- `client/app/src/dual_editor/interact/`
- `client/app/src/code_editor/`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-1060](s-1060-flux-tool-wire-cut-pull-and-ref-spawn.md) · [s-1062](s-1062-formula-dsl-flow-syntax-and-catalog-completion.md) · [s-1047](s-1047-shader-node-and-typed-ir.md) · [s-1051](s-1051-shader-dsl-scene-diff-apply.md) · [s-1052](s-1052-shader-spatial-node-editor.md)
