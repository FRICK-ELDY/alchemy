---
id: s-906
slug: hierarchy-grab-drop-reparent
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-905]
---

# s-906 — ヒエラルキー行のグラブ＆ドロップによる階層 Reparent

> 対応 Issue: [#906](https://github.com/FRICK-ELDY/alchemy/issues/906)

**届ける結果（体感 1 文）:** ヒエラルキー上のオブジェクト行をグラブして別のオブジェクト行（または `* Root`）の上でグラブを離すだけで、その階層の子へ安全に Reparent できる。

根拠: [inspector-grab-ref-and-hierarchy-plan.md](../../memo/inspector-grab-ref-and-hierarchy-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| [s-905](s-905-inspector-grab-reference-bind.md) の `GrabbedRefPayload::Entity { entity_id: child_id }` を保持したまま、他のヒエラルキー行（`target_entity_id`）または `* Root`（`INSPECT_ACTION_REPARENT_ROOT` → `0`）の上で Grab を離したとき、既存の署名付き `InspectorAction::ReparentNode { child_entity_id, new_parent_entity_id }` を発行する | 同一親配下における兄弟並び順（Sibling order）の並べ替え（現行 `SceneStore` は `EntityId` 昇順決定論） |
| 参照適用との操作分離を維持する：参照フィールドは **Primary インタラクトのみ**（離しても適用しない）、`GrabbedRefPayload::Component` はヒエラルキー行で離しても Reparent しない、空間や非対象領域で離した場合は保持解除のみ行う | コンポーネント行のドラッグ＆ドロップによる別エンティティへのコンポーネント移設 |
| 自分自身・自分の子孫（visited ガード付き循環判定）・現在の親と同一（no-op）・非 live エンティティ・`read_only` パネルへのドロップをすべて fail-closed 拒否し、`ReparentNode` を発行しない | ドラッグ中の仮親付けのネットワーク先行同期（ドロップ確定時のみ `EditReparent` を 1 回送信） |
| 複数枚共有インスペクター（s-887：パネル A のヒエラルキー行を掴み → パネル B のヒエラルキー行上で離す）にも対応し、ホバー中の有効ドロップ先（ヒエラルキー行 / `* Root`）にローカルハイライトを表示する | `protocol/`・`host-server/` ワイヤ変更、および既存の `expected_parent` CAS・Undo・ACL の緩和 |

## 完了条件

- [ ] `GrabbedRefPayload::Entity` を保持して別の live ヒエラルキー行上で Grab を離したとき `InspectorAction::ReparentNode { child_entity_id, new_parent_entity_id }` が発行され、`* Root` 行上で離したとき `new_parent_entity_id = 0` が発行される単体テストが緑
- [ ] 自分自身・自分の子孫（直下および 2 階層以上の深い子孫）・現在の親と同一・非 live エンティティ（移動元／移動先いずれか）・`read_only` パネルへのドロップがすべて fail-closed で拒否され、`ReparentNode` が発行されないテストが緑
- [ ] 操作分離の回帰テストが緑：参照フィールド上で Grab を離しても参照適用・Reparent いずれも発火しないこと、`GrabbedRefPayload::Component` をヒエラルキー行や `* Root` 上で離しても Reparent が発火しないこと、パネル外の空間で離すと保持解除のみになること
- [ ] 複数枚共有インスペクター（パネル A → パネル B）を跨いだドロップ Reparent、および Desktop（RMB リリース）・OpenXR（Grip リリース）両経路で `SpatialLensCommand::Action(InspectorAction::ReparentNode { .. })` が確実に発行されるテストが緑
- [ ] `GrabbedRefPayload::Entity` 保持中にヒエラルキー行および `* Root` へホバーしたとき、有効なドロップ先のみハイライト描画され、無効ターゲット（自身・子孫・現親）は有効ハイライトされないことが描画プリミティブテストで緑
- [ ] `architecture/current/10_client_app.md` の `spatial_lens/` 節を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/spatial_lens/extract/state/{ref_bind.rs,click.rs,model.rs}`
- `client/app/src/spatial_lens/extract/layout/hierarchy_pane.rs`
- `client/app/src/spatial_lens/controller/{session.rs,tick.rs}`
- `client/app/src/surface/desktop/grab_laser/hold.rs`
- `client/app/src/surface/xr/core/frame/{grab_step.rs,lens_step.rs}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/inspector-grab-ref-and-hierarchy-plan.md) · [s-905](s-905-inspector-grab-reference-bind.md)
