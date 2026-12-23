---
id: s-1047
slug: shader-node-and-typed-ir
status: planned
area: [protocol, shared-sim, host, docs]
surface: [desktop, vr]
depends_on: [s-1041, s-909]
---

# s-1047 — `ShaderNode` コンポーネント登録と型付き Shader IR・予算検証

> 対応 Issue: [#1047](https://github.com/FRICK-ELDY/alchemy/issues/1047)

**届ける結果（体感 1 文）:** `ShaderRoot` 配下の子 Slot（1 ノード = 1 子 Slot）に型付き `ShaderNode` を配置でき、パラメータ宣言・標準 lilToon/PBS ブロック・算術／サンプリングノードを含む決定論的 DAG IR の抽出と循環隔離・命令数／サンプル数予算検証が機能する。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 8）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::ShaderNode = 37`（帯域 `3700..=3799`、`ComponentRole::Shader`、`arena_summary_bit = None`）を登録し、ノード識別子には子 Slot の既存 `NODE_NAME` を単一利用する（`s-909` `FormulaNode` と同型の 1 ノード = 1 子 Slot 構造） | 宣言的 Shader テキスト DSL のパーサ・フォーマッタ（[s-1048](s-1048-shader-dsl-parser-and-formatter.md)） |
| `client/shared-sim/src/shader_ast/`（Pure Rust・`#![forbid(unsafe_code)]`・ゼロ外部クレート）に型付き Shader IR（`ShaderValueType`: `Float / Vec2 / Vec3 / Vec4 / Color / Texture2D / SurfaceOutput`）とノード演算集合（`ParamFloat / ParamColor / ParamVec4 / ParamTexture`・`Const`・`Uv0 / WorldNormal / ViewDir / WorldPos`・算術/数学・`SampleTex2D`・標準ブロック `ToonRamp / RimLight / MatCap / PbrLighting`・`SurfaceOut`）を定義する | WGSL コード生成・GPU PSO ビルド（[s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md)） |
| `ShaderRoot` 配下から決定論的 `ShaderGraph` を抽出し、Kahn トポロジカルソート・循環隔離・型整合検査・予算検証（`MAX_SHADER_NODES` / `MAX_SHADER_PARAMS` / `MAX_SHADER_TEX_SLOTS` / `MAX_SHADER_SAMPLES` / ループ禁止）を fail-closed 実行し、宣言パラメータの正規化メタデータ表（`ShaderParamSchema`）を出力する | 3D 空間ノード描画・結線 UI（[s-1052](s-1052-shader-spatial-node-editor.md)） |
| `SceneStore::apply` で `ShaderRoot` / `ShaderNode` および配下子 Slot の変更時に専用の `shader_mutation_rev` を進め、定常フレームで無変更時の再抽出をスキップできる | 任意の動的ループ・未検証生 WGSL バイトの埋め込み |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs}` に `SHADER_NODE_*`（帯域 `3700..=3799`）が追加され、帯域・型検証テストが緑
- [ ] `client/shared-sim/src/scene_store/components/` に `ShaderNode = 37` が登録され、`arena_summary_bit = None`（Packed 時の物理・描画・30Hz Frame 負荷ゼロ）テストが緑
- [ ] `client/shared-sim/src/shader_ast/` で DAG 抽出・トポロジカルソート・循環隔離・型不一致拒否・ノード数／サンプル数／パラメータ数予算超過の fail-closed テストと、`ShaderParamSchema` 抽出決定論性テストが緑
- [ ] `client/host-server/src/edit/` で `ShaderNode` の Attach / SetField / `RoomSnapshot` 往復と `EDIT_SCENE` 権限検証テストが緑
- [ ] `architecture/current/07_protocol.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/components/{catalog.rs,assets/shaders/shader_node.rs}`
- `client/shared-sim/src/scene_store/store/apply.rs`
- `client/shared-sim/src/shader_ast/`
- `client/host-server/src/edit/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1041](s-1041-shader-role-and-root-ref.md) · [s-1048](s-1048-shader-dsl-parser-and-formatter.md) · [s-1052](s-1052-shader-spatial-node-editor.md)
