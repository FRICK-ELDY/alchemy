---
id: s-1051
slug: shader-dsl-scene-diff-apply
status: planned
area: [shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-1048, s-1050, s-912]
---

# s-1051 — Shader テキスト ⇄ `ShaderRoot` 子 Slot 群の双方向 Diff Apply とテキスト編集面 UI

> 対応 Issue: [#1051](https://github.com/FRICK-ELDY/alchemy/issues/1051)

**届ける結果（体感 1 文）:** `ShaderRoot` 配下の子 Slot 群をいつでも Shader DSL テキストとして閲覧・編集でき、Apply 時に既存ノード ID と 3D 配置座標を維持したまま `EditSpawnPrefab` と S13 `apply_batch` で双方向同期できる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 12）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/shader_ast/diff/` で `ShaderRoot` 子 Slot 群と新 `ShaderGraph` の AST Diff を決定論的に計算し、`NODE_NAME` 一致優先＋`ComponentId` 昇順タイブレークで既存ノードの `EntityId` / `ComponentId` / Unpack 3D 座標を維持する（`s-912` と同型の 2 経路適用：`EditSpawnPrefab` フェーズ A ＋ S13 `apply_batch` 最大 32 Op フェーズ B） | 文字単位リアルタイム共同テキスト編集 CRDT（ローカル編集バッファ → Apply 確定方式） |
| `SpatialLens` 上で `ShaderRoot` 選択時に Shader テキスト編集面（閲覧・ローカル編集バッファ・行/列エラー診断・Apply / Revert・「標準 lilToon / PBS テンプレートから展開」ボタン）を提供する | フル IDE 機能（シンタックスハイライト・コード補完・マルチカーソル・外部エディタ同期） |
| 構文エラー・型エラー・予算超過時は Op を 1 件も発行せず fail-closed 拒否し、`EDIT_SCENE` 権限・`SCENE_FLAG_LOCKED`・SoftLease・CAS の全セキュリティ境界を維持する | 3D 空間でのノード掴み移動・ワイヤー結線 UI（[s-1052](s-1052-shader-spatial-node-editor.md)） |

## 完了条件

- [ ] `client/shared-sim/src/shader_ast/diff/` に既存変更のみ（`apply_batch`）・新規ノード追加混在（`EditSpawnPrefab`＋`apply_batch`）・新規グラフ丸ごと生成の Diff 計算と `MAX_EDIT_BATCH_OPS = 32` 超過の fail-closed 拒否テストが緑
- [ ] 「Shader DSL テキスト編集 → Apply → `SceneStore` 反映 → 再抽出 → `format_shader_dsl` → WGSL 生成・非同期 PSO 更新」の E2E 往復テスト（既存ノード ID・3D 配置座標保持含む）が緑
- [ ] 構文/型エラー・`read_only` パネル・`SCENE_FLAG_LOCKED`・SoftLease 競合・`EDIT_SCENE` 権限不足（view-only guest）時の fail-closed テストが緑
- [ ] `client/app/src/spatial_lens/` に `ShaderRoot` 用テキスト面（エラー行表示・Apply / Revert・lilToon テンプレート展開）が統合され、他ユーザーの更新受信時もローカル編集中バッファを安全に扱うテストが緑
- [ ] `architecture/current/10_client_app.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/shader_ast/diff/`
- `client/app/src/spatial_lens/`（Shader テキスト面ビュー・2 フェーズ Apply 状態機械）
- `client/host-server/src/edit/{batch.rs,prefab.rs}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1048](s-1048-shader-dsl-parser-and-formatter.md) · [s-1050](s-1050-material-dynamic-params-and-inspector-ui.md) · [s-1052](s-1052-shader-spatial-node-editor.md)
