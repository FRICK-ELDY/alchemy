---
id: s-913
slug: formula-spatial-node-renderer-and-wires
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-909]
---

# s-913 — Unpacked `FormulaNode` の Zero-SubSlot 3D インスタンシングノード描画＆型別ベジェワイヤー可視化

> 対応 Issue: [#913](https://github.com/FRICK-ELDY/alchemy/issues/913)

**届ける結果（体感 1 文）:** Unpacked 状態の `FormulaRoot` 配下ノード群を、UI 子 Slot を量産せずにクライアント専用の 3D インスタンシングパス（カード＆ポート・非共面 3D ベジェワイヤーリボン・MSDF ラベル＝定数 3 ドローコール）で軽量描画でき、型別の色分けワイヤーと Packed 時の負荷 0 を両立できる。

根拠: [dual-ast-kernel-plan.md](../../memo/dual-ast-kernel-plan.md)（Slice 5）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Unpacked（`FORMULA_ROOT_UNPACKED == true`）の `FormulaRoot` 配下子 Slot（1 ノード = 1 子 Slot）から、UIX 子 Slot を 1 つも生成せず、**`client/app/src/dual_editor/` 専用の 3D インスタンシング描画パス**（① 3D ノードカード＆ポートドット ② 異なる 3D Transform のポート間を結ぶ非共面 3D ベジェワイヤーリボン ③ 既存 MSDF フォントアトラス共有の 3D テキスト＝計 3 ドローコール固定）で一括描画する | ノードの掴み移動・ポート結線操作・Pack/Unpack 切替インタラクション（[s-914](s-914-formula-spatial-node-wiring-and-pack-unpack.md)） |
| ワイヤーおよびポートドットを型別（`Bool` / `I32` / `F32` / `Vec3` / `Quat` / `EntityRef` / `ComponentRef`）およびレーン別（Dataflow 実線系 vs Impulse 強調色系）で色分け表示し、循環隔離ノードやスキーマ不一致・欠損参照ノードを視覚的に警告表示する | 60Hz ごとの全ノードライブ実行値のネットワーク常時配信（空間カード描画は `SceneStore` の構造・定数・接続状態と既存 `RenderFrame` 範囲に限定し、追加帯域を増やさない） |
| Packed（`FORMULA_ROOT_UNPACKED == false`）のグラフおよびクライアント側のノード表示トグル OFF 時はインスタンス生成数 0・ドローコール発行 0 を保証し、定常フレーム（グラフ無変更かつ Transform 無変更時）の不要なバッファ再パックを抑止する | 2D OBB パネル専用である `SpatialLensGpu` / 未実装 `UiPrimKind::CubicBezierWire` への無理な統合、および `SceneStore` / `protocol/` / `host-server/` のワイヤ形式変更 |
| Desktop および OpenXR（両眼 VR）の双方の 3D 描画パスへ統合し、描画上限（`MAX_LOGIC_NODES_PER_TICK` 準拠のインスタンス予算）を厳守してフレームレート低下を防ぐ | 3D 空間上での任意ズーム／ミニマップ／ノード自動レイアウトアルゴリズム（最小限の整列配置のみ） |

## 完了条件

- [ ] `client/app/src/dual_editor/`（`extract.rs` / `pack.rs` / `gpu/` / `shaders/`）に、3D ノードカード＆ポートインスタンス・非共面 3D ベジェワイヤーリボンインスタンス・MSDF ラベルインスタンス（計 3 パス定数ドローコール）のパック＆ WGSL シェーダが実装され、Packed 時および表示トグル OFF 時にインスタンス数 0・ドローコール 0 となる単体テストが緑
- [ ] 全 `FormulaValueType`（7 種）と Impulse ポートの型別色分け、非共面 3D ポート座標間のベジェ制御点生成（非有限座標の fail-closed 除外）、および循環隔離ノード・欠損ターゲット参照の警告表示テストが緑
- [ ] 100 ノードの Unpacked グラフをパックしたときに `SceneStore` の Entity / Component 数が一切増えないこと（Zero-SubSlot 保証）と、グラフ／Transform 無変更時のダーティスキップ（再パック抑止）を検証するテストが緑
- [ ] Desktop（`surface/desktop/`）および OpenXR（`surface/xr/`）の 3D 描画パスへ Unpacked ノードカード＆ 3D ベジェワイヤーが結線され、シェーダ検証（`naga` / `wgpu` コンパイル）および既存描画テストを含め全テストが緑
- [ ] `architecture/current/10_client_app.md` の `dual_editor/`（新規）および描画パイプライン節を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/dual_editor/`（新規モジュール：抽出・インスタンスパッカ・色テーブル・ダーティ管理・`gpu/`・`shaders/`）
- `client/app/src/spatial_lens/msdf.rs`（既存 MSDF フォントアトラスの読み取り共有）
- `client/app/src/surface/desktop/` · `client/app/src/surface/xr/`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/dual-ast-kernel-plan.md) · [s-909](s-909-formula-components-and-typed-ir.md) · [s-914](s-914-formula-spatial-node-wiring-and-pack-unpack.md)
