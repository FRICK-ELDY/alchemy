---
id: s-1060
slug: flux-tool-wire-cut-pull-and-ref-spawn
status: planned
area: [shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1057, s-1059, s-905]
---

# s-1060 — `FluxTool` 空間操作強化（ワイヤー切断・Input/Display 引き出し・参照からノード生成）

> 対応 Issue: [#1060](https://github.com/FRICK-ELDY/alchemy/issues/1060)

**届ける結果（体感 1 文）:** `FluxTool` を使ってレーザーでワイヤーを切断し、入力ポートから `Const`（Input）・出力ポートから `Display` を空空間へ引き出して自動生成し、Inspector から掴んだコンポーネント参照を Source / Drive / Set ノードへ一発変換できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 5）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/dual_editor/` で 3D ベジェワイヤーの軽量ピッキングおよび `FluxTool` によるワンアクション切断（対象入力ポートの `FORMULA_NODE_IN_*` / `FORMULA_NODE_IMPULSE_IN` を `0` へ `EditSetField`）を Desktop・VR 両対応で実装する | 複数ワイヤーの一括スワイプ切断アニメーションのネットワーク同期（確定 `EditSetField` のみ同期） |
| 入力ポートから空空間へドラッグして離したとき、対象ポートの `FormulaValueType` に一致する `Const` ノードを自動スポーン＋結線し、出力ポートから空空間へドラッグして離したときは `Display` ノードを自動スポーン＋結線する（`shared-sim` の型推論ヘルパで単一定義） | 複数ノードの一括矩形選択・ノードグループ化・自動レイアウト整形 |
| `s-905` の `HeldRefGrab`（Inspector から掴んだ `Component` / フィールド参照）を `FluxTool` 装備中に空空間へドロップすると、選択モードに応じて `ReadComponentField`（Source）・`DriveField`（Drive）・`SetField`（Write）ノードを型検証済みフィールド ID 付きで自動スポーンする（不正フィールド・`ComponentRole::Logic` 自己書換・`read_only`・`SCENE_FLAG_LOCKED` は fail-closed 拒否） | 認証・認可・SoftLease・CAS・権限ゲート（`EDIT_SCENE`）の緩和 |

## 完了条件

- [ ] `client/shared-sim/src/dual_ast/ast/formula_connect/` にポート自動引き出し時の型推論・デフォルト定数生成および外部フィールド参照からの Source / Drive / Set ノード仕様生成ヘルパが実装され、不正型・自己書換 fail-closed テストが緑
- [ ] `client/app/src/dual_editor/pick.rs` と `interact/` に 3D ベジェワイヤー交差判定・ワイヤー切断・空空間への Input(`Const`) / `Display` 自動引き出し生成（2 段階確定または `EditSpawnPrefab`＋`EditSetField`）の単体テストが緑
- [ ] `HeldRefGrab` 保持中の `FluxTool` 空間ドロップで `ReadComponentField` / `DriveField` / `SetField` ノードが自動生成され、`read_only`・`SCENE_FLAG_LOCKED`・非対応ロールでは fail-closed 拒否＋ローカル警告フィードバックが出るテストが緑
- [ ] Desktop（LMB/RMB/修飾キー）および OpenXR（Trigger/Grip）双方の入力ルーティング・既存ノード移動／結線との非競合テストが緑
- [ ] `architecture/current/{10_client_app.md,12_shared_sim.md}` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/dual_ast/ast/formula_connect/`
- `client/app/src/dual_editor/{pick.rs,interact/wire.rs,interact/commands.rs,interact/mod.rs,interact/tests.rs}`
- `client/app/src/spatial_lens/controller/ref_grab.rs`
- `client/app/src/surface/{desktop/,xr/}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-1057](s-1057-formula-flow-control-and-display-node.md) · [s-1059](s-1059-node-browser-panel-and-spatial-spawn.md) · [s-905](s-905-inspector-grab-reference-bind.md)
