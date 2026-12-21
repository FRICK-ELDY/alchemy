---
id: s-912
slug: formula-dsl-scene-diff-apply
status: planned
area: [shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-910, s-911]
---

# s-912 — Formula テキスト ⇄ `FormulaRoot` 子 Slot 群の双方向 Diff Apply 同期とテキスト面 UI

> 対応 Issue: [#912](https://github.com/FRICK-ELDY/alchemy/issues/912)

**届ける結果（体感 1 文）:** `FormulaRoot` 配下の子 Slot 群をいつでも Formula テキストとして閲覧・編集でき、確定（Apply）時に AST Diff を既存の `EditSpawnPrefab` と S13 `apply_batch` で適用して既存ノード ID と 3D 配置座標を維持しながらグラフを双方向同期できる。

根拠: [dual-ast-kernel-plan.md](../../memo/dual-ast-kernel-plan.md)（Slice 4）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `FormulaRoot` 配下の現行子 Slot 群と新 AST との差分（追加・変更・不要ノード削除）を決定論的に計算し、子 Slot の既存 `NODE_NAME`（有効な一意識別子）一致を優先、重複・未命名ノードは `ComponentId` 昇順タイブレークでマッチングして、既存ノードの `EntityId` / `ComponentId` および Unpack 時の 3D 配置座標を極力維持する | テキスト同時編集用の文字単位テキスト CRDT（ローカル編集中バッファ → Apply 確定方式） |
| 現行 `host-server/src/edit/batch.rs` の仕様（`CreateNode` のホスト側 ID 採番・`MAX_EDIT_BATCH_OPS = 32` 上限）と整合する 2 経路適用を実装する：(1) 既存ノードの変更・結線変更・削除のみなら S13 `apply_batch`（最大 32 Op、超過は fail-closed 拒否）で 1 `scene_rev` 原子的適用；(2) 新規ノード追加を含む場合は、新規子 Slot 群＋`FormulaNode`＋初期プロパティ＋内部参照リマップを **1 回の `EditSpawnPrefab`**（フェーズ A）で一括原子生成し、確定 `EditCommit` の `entity_remap` / `component_remap` から実 ID を取得後に既存ノードの `SetField` と不要ノードの `Despawn` を S13 `apply_batch`（フェーズ B、最大 32 Op）で適用する | フェーズ A（`EditSpawnPrefab`）とフェーズ B（`apply_batch`）を跨ぐ混在変更の単一 `scene_rev` 原子性（グラフ丸ごと新規作成・既存ノードのみ変更は 1 `scene_rev` 原子的；フェーズ A 失敗時は無変更中止、フェーズ B 失敗時は診断表示＋既存 Undo / 再 Apply で復旧） |
| クライアントの `SpatialLens`（共有インスペクター）上で `FormulaRoot` 選択時に Formula テキスト面（閲覧・ローカル編集バッファ・行/列エラー表示・Apply / Revert ボタン）を提供し、`FormulaRoot` / `FormulaNode` 編集には `EDIT_SCENE`（＋ `SCENE_FLAG_LOCKED` / SoftLease / CAS）、共有インスペクター操作には `OPERATE_INSPECTOR` をそれぞれ尊重する | フル機能 IDE（シンタックスハイライト・コード補完・マルチカーソル・IME 外部エディタ連携）および構文エラー途中テキストの強制保存 |
| テキスト Apply 後に `FormulaRoot` 子 Slot 群から再フォーマットしたテキストが AST 等価であり、適用直後から `host-server` の 60Hz `DualAstKernel` が新グラフを即時実行する | 3D 空間でのノード掴み移動・ポート結線・Pack/Unpack UI（[s-913](s-913-formula-spatial-node-renderer-and-wires.md)・[s-914](s-914-formula-spatial-node-wiring-and-pack-unpack.md)） |

## 完了条件

- [ ] `client/shared-sim/src/dual_ast/diff/` に `FormulaRoot` 子 Slot 群 ⇄ `FormulaGraph` の AST Diff 計算（`NODE_NAME` マッチング＋重複・未命名ノードの `ComponentId` 昇順タイブレーク・`EditSpawnPrefab` ペイロード生成・S13 `apply_batch` Op 生成・`MAX_EDIT_BATCH_OPS = 32` 超過の fail-closed 拒否）が実装され、単体テストが緑
- [ ] 「テキスト編集 → Apply（既存変更のみ／新規ノード追加混在／グラフ丸ごと新規作成）→ `SceneStore` 適用 → 再抽出 → `format_formula_dsl`」の E2E 往復テスト（既存ノード ID・3D 配置座標保持を含む）が緑
- [ ] 構文エラー・型エラー・`read_only` パネル・`SCENE_FLAG_LOCKED` 配下・SoftLease 競合・`EDIT_SCENE` 権限不足（view-only guest）・フェーズ A 失敗時の無変更中止およびフェーズ B 失敗時の診断表示を検証するテストが緑
- [ ] `client/app/src/spatial_lens/` に `FormulaRoot` 用テキスト面（ローカル編集状態・構造化エラー行表示・Apply / Revert アクション）が統合され、他ユーザーの `FormulaRoot` 変更受信時もローカル未適用編集中バッファを安全に扱うテストが緑
- [ ] `architecture/current/10_client_app.md` と `12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/dual_ast/diff/`（新規モジュール）
- `client/app/src/spatial_lens/`（Formula テキスト面ビュー・2 フェーズ Apply 状態機械）
- `client/host-server/src/edit/{batch.rs,prefab.rs}`（`FormulaNode` Prefab 生成・バッチ検証整合確認）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/dual-ast-kernel-plan.md) · [s-910](s-910-formula-dataflow-impulse-kernel.md) · [s-911](s-911-formula-dsl-parser-and-formatter.md) · [s-914](s-914-formula-spatial-node-wiring-and-pack-unpack.md)
