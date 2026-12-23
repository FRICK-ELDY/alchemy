---
id: s-1049
slug: shader-ir-wgsl-codegen-and-async-pso
status: planned
area: [shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1042, s-1048]
---

# s-1049 — Shader IR からの検証済み WGSL 生成と非同期 PSO ビルド（E1-2）・フォールバック

> 対応 Issue: [#1049](https://github.com/FRICK-ELDY/alchemy/issues/1049)

**届ける結果（体感 1 文）:** 型検証済み Shader IR から `FrameLights` 契約・uniform control flow・16B アライン Uniform レイアウトを自動保証する WGSL を生成し、裏スレッドの非同期 PSO ビルドとハッシュキャッシュ＋標準 PBS/lilToon フォールバックにより VR 描画を止めずにカスタムシェーダーを適用できる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 10）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/shader_ast/wgsl_emit/` が型検証済み `ShaderGraph` から決定論的に WGSL ソースと `ShaderUniformLayout`（16B アライン・`#[repr(C)]` 整合・`@group(0)/(1)/(2)` 契約準拠）を生成する。すべての `textureSample` を `discard` 前の uniform control flow に自動配置し、非有限出力を `clamp` / `select` で防御する | ユーザー入力の生 WGSL テキスト直接実行（Dual-AST 経由の検証済み生成のみ） |
| `client/app/src/material/async_pso.rs` が生成 WGSL の BLAKE3 ハッシュをキーとした PSO キャッシュと裏スレッド非同期コンパイル（E1-2）を提供し、メインスレッド描画ループ（VR 90〜120Hz）を同期停止させない | ディスク永続シェーダーパイプラインキャッシュのネットワーク共有 |
| コンパイル待機中・コンパイル失敗時・循環/予算超過シェーダー時は、標準 PBS または標準 lilToon パイプラインへ安全にフォールバックし、描画クラッシュやフレームドロップを一切起こさない | マテリアル側からの動的パラメータ上書き編集 UI（[s-1050](s-1050-material-dynamic-params-and-inspector-ui.md)） |

## 完了条件

- [ ] `client/shared-sim/src/shader_ast/wgsl_emit/` が標準 lilToon テンプレート・PBS テンプレート・カスタム Dual-AST グラフから決定論的 WGSL と `ShaderUniformLayout`（16B 倍数サイズ・全オフセット検証済み）を生成し、スナップショット／レイアウトテストが緑
- [ ] 生成 WGSL を wgpu（エラー検証スコープ付き）でコンパイル検証するテストが通り、不正 IR はコード生成前に fail-closed 拒否される
- [ ] `client/app/src/material/async_pso.rs` で非同期ビルド状態遷移（Pending → Ready / Failed）・BLAKE3 キャッシュヒット・同時ビルド数上限・コンパイル中／失敗時フォールバックを検証する単体テストが緑
- [ ] `SceneGpu` の描画パスで `ShaderMode::DualAst` を指すマテリアルが準備完了後に自動切替され、待機中はフォールバックで描画継続できる
- [ ] `architecture/current/10_client_app.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/shader_ast/wgsl_emit/`
- `client/app/src/material/async_pso.rs` · `client/app/src/material/mod.rs`
- `client/app/src/scene/gpu/{init.rs,draw_prepare.rs,draw_pass.rs}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1042](s-1042-texture2d-asset-and-gpu-cache.md) · [s-1048](s-1048-shader-dsl-parser-and-formatter.md) · [s-1050](s-1050-material-dynamic-params-and-inspector-ui.md)
