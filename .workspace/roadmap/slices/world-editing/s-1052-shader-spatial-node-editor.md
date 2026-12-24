---
id: s-1052
slug: shader-spatial-node-editor
status: done
area: [client, shared-sim, docs]
surface: [desktop, vr]
depends_on: [s-1047, s-1051, s-913, s-914]
---

# s-1052 — 3D 空間 Shader ノードエディタ（`dual_editor` 統合・Pack/Unpack・ポート結線）

> 対応 Issue: [#1052](https://github.com/FRICK-ELDY/alchemy/issues/1052)

**届ける結果（体感 1 文）:** `ShaderRoot` を Unpack すると Zero-SubSlot 3D インスタンシング（3 ドローコール固定）で空間上にノードカードとワイヤーが表示され、Desktop・VR 両方で掴み移動・ポート結線・`s-905` 参照グラブ・Pack/Unpack を複数人同時編集できる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 13）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/dual_editor/` の Zero-SubSlot 3D インスタンシングレンダラ（カード＆ポート・3D ベジェワイヤー・MSDF ラベルの計 3 ドローコール固定）を `FormulaRoot` / `FormulaNode` に加えて `ShaderRoot` / `ShaderNode` へ拡張する | ノードカード上のリアルタイムシェーダーサムネイル（ノードごと RTT プレビュー描画） |
| Packed（`SHADER_ROOT_UNPACKED == false`）または編集表示トグル OFF 時は 0 インスタンス・0 ドローコール・0 ピック判定・物理非干渉を保証する | 複数ノードの矩形ボックス一括選択・マクロサブグラフ折り畳み |
| Unpacked 時のノード掴み移動（ローカルプレビュー＋離し時 `POS_X/Y/Z` バッチ Commit）、ポート間ワイヤー結線／切断（型互換＋循環検査 fail-closed）、`s-905` 参照グラブ（`Texture2D` → `ParamTexture` 等）、Pack/Unpack トグルを Desktop・VR 両対応で実装し、テキスト編集面（`s-1051`）と即座に相互反映する | 60Hz リアルタイム中間値プレビューのネットワーク配信 |

## 完了条件

- [x] `client/app/src/dual_editor/` が `ShaderRoot` / `ShaderNode` を抽出し、全 `ShaderValueType`（`Float / Vec2 / Vec3 / Vec4 / Color / Texture2D / SurfaceOutput`）の識別カラーと循環／型不一致ノードの警告表示をテストで検証できる
- [x] Packed 時およびトグル OFF 時に 0 インスタンス・0 ドローコール・0 ピックヒットになるテストが緑
- [x] ノード掴み移動・ポート結線／切断・型不一致／循環結線の fail-closed 拒否・`s-905` 参照グラブ・Pack/Unpack コマンド生成の単体テストが緑
- [x] 3D ノード結線後に `ShaderRoot` のテキスト DSL 表現が一致更新され、逆にテキスト Apply 後のノード配置が維持される統合テストが緑
- [x] `architecture/current/10_client_app.md` を同一 PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/dual_editor/{extract/{mod,formula,shader}.rs,instances.rs,interact/,pick.rs,colors.rs,label_pack.rs,pack.rs,shader_tests.rs}`（`interact/` は `mod.rs` / `commands.rs` / `wire.rs` / `wire_cut.rs` / `node_move.rs` / `shader_tests.rs` / `shader_edge_tests.rs`）
- `client/shared-sim/src/shader_ast/connect/`（ポート結線・循環事前検査・`s-905` 外部参照バインド検証ヘルパ）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1047](s-1047-shader-node-and-typed-ir.md) · [s-1051](s-1051-shader-dsl-scene-diff-apply.md)
