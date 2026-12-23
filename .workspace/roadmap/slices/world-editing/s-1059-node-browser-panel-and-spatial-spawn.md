---
id: s-1059
slug: node-browser-panel-and-spatial-spawn
status: planned
area: [protocol, shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-1056, s-1058, s-887]
---

# s-1059 — ノード専用パネル（`NodeBrowser`）とカテゴリ選択からの空間ノードスポーン

> 対応 Issue: [#1059](https://github.com/FRICK-ELDY/alchemy/issues/1059)

**届ける結果（体感 1 文）:** Resonite の `Category:ProtoFlux` のように専用パネル上でカテゴリ階層と検索からノードを選び、`FluxTool` で 3D 空間の任意の位置に取り出して（スポーンして）そのまま結線できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 4）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentKind::NodeBrowser = 41`（`ComponentRole::Ui`、`ComponentCategory::UI`、帯域 `4100..=4199`：`NODE_BROWSER_DOMAIN = 4100`, `NODE_BROWSER_CATEGORY_HASH = 4101`、`arena_summary_bit = None`）を登録し、`SceneInspector`（`s-886` / `s-887`）と同型の Grabbable 共有空間パネル（`ObjectRoot` + `Canvas` + driven `BoxCollider` + `Grabbable` + `NodeBrowser`）としてスポーン・操作できる | ノードカード上のリアルタイムプレビューサムネイルやユーザー定義マクロ／サブグラフのブラウザ登録 |
| `client/app/src/node_browser/` で `NodeCatalog` から自動生成されるカテゴリ階層ドリルダウン・パンくず戻る・インクリメンタル検索・ドメイン切替タブ（`Formula` / `Shader`）・ポート型色バッジを既存 `SpatialLensGpu` / `AdaptedViewBuilder` 描画基盤で表示する | `Shader` タブからの `ShaderNode` スポーン結線（[s-1063](s-1063-shader-node-catalog-browser-and-tool-integration.md) までは Formula のみ活性、Shader は未登録時に空状態表示） |
| パネルで選択中のノード種別を `FluxTool` の Primary 操作（レーザー先端座標）で `EditSpawnPrefab` 発行して空間へ即時スポーンする（`packing_root_entity_id` が有効な `FormulaRoot` ならその子 Slot として配置、未設定時は `FormulaRoot`（Unpacked=`true`）＋子ノードを 1 回の `EditSpawnPrefab` で原子生成）。`read_only` / `EDIT_SCENE` 不在 / `SCENE_FLAG_LOCKED` 時は fail-closed で一切 Op を出さない | ポートからの Input/Display 自動引き出しやワイヤー切断（[s-1060](s-1060-flux-tool-wire-cut-pull-and-ref-spawn.md)） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs}` および `ui/node_browser.rs` に `ComponentKind::NodeBrowser = 41` とフィールド `4100..=4101` が登録され、不正ドメイン値 fail-closed テストが緑
- [ ] `client/app/src/node_browser/` のカテゴリ階層遷移（ルート → `Math` → `Trig` → 戻る）・インクリメンタル検索・ドメイン切替・選択状態保持の単体テストが緑
- [ ] 選択中ノードから生成される `EditSpawnPrefab`（既存 `FormulaRoot` 配下への 1 ノード追加、および `Packing Root` 未指定時の `FormulaRoot` 自動作成＋初回ノード原子生成）が `host-server` で受理され、`SceneStore` 反映後に `dual_editor` で即座に表示・結線可能になる統合テストが緑
- [ ] `read_only`・`EDIT_SCENE` 権限なし・`SCENE_FLAG_LOCKED` 時の fail-closed 拒否テストおよび共有パネルの `OPERATE_INSPECTOR` 権限テストが緑
- [ ] `architecture/current/{07_protocol.md,10_client_app.md,11_host_server.md,12_shared_sim.md}` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/components/{catalog.rs,ui/node_browser.rs,ui/mod.rs}`
- `client/app/src/node_browser/`（新規：`mod.rs`, `state.rs`, `layout.rs`, `spawn.rs`, `prefab.rs`, `tests.rs`）
- `client/app/src/spatial_lens/`（パネル描画・レーザー交差の共通利用）
- `client/app/src/tools/` · `client/app/src/dual_editor/interact/`
- `client/host-server/src/edit/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-1056](s-1056-node-catalog-and-formula-math-time-ops.md) · [s-1058](s-1058-flux-common-tool-and-context-radial.md) · [s-887](s-887-shared-inspector-multi-user-and-permission-gate.md)
