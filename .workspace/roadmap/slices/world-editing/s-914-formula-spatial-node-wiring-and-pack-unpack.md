---
id: s-914
slug: formula-spatial-node-wiring-and-pack-unpack
status: planned
area: [shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-910, s-912, s-913, s-905]
---

# s-914 — 3D 空間ノード掴み移動・ポート結線・Pack/Unpack と複数人同時編集統合

> 対応 Issue: [#914](https://github.com/FRICK-ELDY/alchemy/issues/914)

**届ける結果（体感 1 文）:** Desktop・VR の双方で複数人が同じ `FormulaRoot` の空間ノードを掴んで配置し、ポート同士や `s-905` の参照グラブで型安全に結線し、完成後はワンアクションで Pack / Unpack を切り替えられる。

根拠: [dual-ast-kernel-plan.md](../../memo/dual-ast-kernel-plan.md)（Slice 6）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Unpacked ノードカード・各入力/出力ポートに対するクライアント側軽量ピッキング（物理 `BoxCollider` / `RigidBody` を使わない専用レイ交差判定）を実装し、通常オブジェクトの Grab や UIX 操作と競合させずに Desktop（LMB/RMB）・OpenXR（Trigger/Grip）双方で操作できる | 掴んだワイヤー先端や編集中一時カーソルの 60Hz ネットワーク常時同期（ローカルプレビューのみ；確定結線とノード配置確定のみ既存 `EditSetField` / POS バッチで同期） |
| ノードカードの掴み移動（ローカル揮発移動プレビュー → 解放時に既存ワールド座標 `POS_X/Y/Z` の最大 3 Op POS バッチ 1 `EditProposal` で確定；親 `FormulaRoot` 移動時は既存の Depth Bucket 階層伝播 `x00ef` で子 Slot が追従）と、ポート間ドラッグ結線（出力ポート → 適合する入力ポート / Impulse ポートへ `FORMULA_NODE_IN_*` / `FORMULA_NODE_IMPULSE_IN` を `EditSetField` で確定）および結線解除を実装する | 複数ノードの一括範囲選択（ボックス選択）・ノードグループ化・マクロサブグラフ化 |
| 接続の型適合・自己接続・Dataflow 循環形成の事前検証ヘルパー（`dual_ast::ast::can_connect_port` 等）を `shared-sim` に単一定義化し、クライアント UI とホストの検証規則を一致させる。また `s-905` の `HeldRefGrab`（Inspector からの `EntityRef` / `ComponentRef` グラブ）を `FormulaNode` の外部参照入力・ターゲットポートへ Primary インタラクトで適用できる | 新規ノード種別のユーザー定義プラグイン／動的コンポーネント登録 |
| Inspector および空間操作から `FormulaRoot` の **Pack / Unpack**（`FORMULA_ROOT_UNPACKED` トグル）と新規ノード追加／削除を行え、Pack 時に各ノード子 Slot の配置座標を保持したまま 3D 空間から即座に格納し、再 Unpack で元の配置へ復元する | 認証・認可・SoftLease・CAS・権限ゲート（`FormulaRoot`/`FormulaNode` 編集の `EDIT_SCENE`・`SceneInspector` 操作の `OPERATE_INSPECTOR`）の緩和 |
| 複数人が同一 `FormulaRoot` の異なるノードを同時に移動・結線してもノード単位 LWW / SoftLease / 個人別 Undo で競合せず、隣に開いた Formula テキスト面（[s-912](s-912-formula-dsl-scene-diff-apply.md)）へ即座に反映される | テキスト面と空間面の文字単位リアルタイム同時打鍵 CRDT |

## 完了条件

- [ ] `client/shared-sim/src/dual_ast/ast/` にポート接続互換・自己接続・Dataflow 循環形成を事前判定する純ロジックヘルパー（`can_connect_port` 等；`SetVar → StateVar` フィードバック辺は正当受理）が実装され、単体テストが緑
- [ ] `client/app/src/dual_editor/` にノードカード・ポート専用ピッキング、ノード掴み移動（解放時 `POS_X/Y/Z` 3 軸 POS バッチ 1 `EditProposal` 確定）、ポート間結線・解除（型不一致・自己接続・循環形成は fail-closed 拒否＋ローカル視覚フィードバック）の単体テストが緑
- [ ] `s-905` の `HeldRefGrab` で Inspector から掴んだ `Entity` / `Component`（例：`Button` / `Slider` / `Light` / `Material`）を Unpacked `FormulaNode` のポートへ Primary インタラクトで結線でき、不適合型・`read_only`・`SCENE_FLAG_LOCKED` で fail-closed 拒否するテストが緑
- [ ] Pack ⇄ Unpack（`FORMULA_ROOT_UNPACKED`）切替で、Pack 中は 3D 空間描画・ピッキング対象が 0 になり、再 Unpack で子 Slot の 3D 配置座標が復元されるテストが緑
- [ ] Desktop（LMB/RMB）および OpenXR（Trigger/Grip、左右ハンド整合）の入力アービトレーションテスト（ノード／ポート上ではワールド Grab を抑止し、空間外では通常 Grab が動く）が緑
- [ ] 複数ユーザー統合テスト（ユーザー A がノード 1 を移動しつつユーザー B がノード 2 を結線 → 双方の `SceneStore` が収束し、テキスト面表示および `host-server` 60Hz `DualAstKernel` の実行結果が一致）が緑
- [ ] `architecture/current/10_client_app.md` と `11_host_server.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/dual_ast/ast/`（ポート接続互換・循環事前検証ヘルパー）
- `client/app/src/dual_editor/`（ピッキング・ノード移動・ポート結線・Pack/Unpack・プレビューワイヤー）
- `client/app/src/spatial_lens/`（`HeldRefGrab` 連携・Inspector Pack/Unpack ボタン）
- `client/app/src/surface/desktop/` · `client/app/src/surface/xr/`
- `client/host-server/src/edit/acl/`（`EDIT_SCENE`・`SCENE_FLAG_LOCKED`・SoftLease 整合確認）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)

← [設計計画書](../../memo/dual-ast-kernel-plan.md) · [s-910](s-910-formula-dataflow-impulse-kernel.md) · [s-912](s-912-formula-dsl-scene-diff-apply.md) · [s-913](s-913-formula-spatial-node-renderer-and-wires.md) · [s-905](s-905-inspector-grab-reference-bind.md)
