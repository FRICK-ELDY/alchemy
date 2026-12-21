---
id: s-905
slug: inspector-grab-reference-bind
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-904]
---

# s-905 — Resonite 形式の参照グラブ（ID 掴み・インタラクト適用・ローカル表示・旧 `[Pick]` 完全置換）

> 対応 Issue: [#905](https://github.com/FRICK-ELDY/alchemy/issues/905)

**届ける結果（体感 1 文）:** Desktop・VR の双方でコンポーネントヘッダまたはヒエラルキー行をグラブして ID をローカルに掴み、参照先フィールドへインタラクト（Primary）するだけで型安全に参照を付けられ、従来のクリック `[Pick]` 方式が完全に置き換わる。

根拠: [inspector-grab-ref-and-hierarchy-plan.md](../../memo/inspector-grab-ref-and-hierarchy-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `SpatialLensController` にパネル横断のローカル揮発状態 `HeldRefGrab`（`GrabbedRefPayload::Entity { entity_id }` / `GrabbedRefPayload::Component { owner_entity_id, component_id, kind }`）を持ち、複数枚共有インスペクター（s-887）を跨いで参照を掴み・適用できる | 掴んだ参照トークンの他ユーザーへのネットワーク共有（共有 `ReferenceProxy` Slot 化） |
| Desktop（RMB）および OpenXR（Grip）で、コンポーネントヘッダまたはヒエラルキー行をグラブするとパネル本体のワールド Grab（`held_grab`）を開始せず `HeldRefGrab` を開始し、パネル余白など対象外領域では従来どおり共有パネル本体の移動 Grab が動作する | 参照フィールド上での Grab リリース（ドロップ）による参照適用（適用トリガーは Primary インタラクトのみ） |
| 参照の適用は **Grab 保持中に参照フィールドへ Primary（Desktop LMB / XR Trigger）でインタラクトしたときのみ** 発火し、既存の署名付き `InspectorAction::SetComponentField` を発行する。適用後も Grab 保持を続けて複数フィールドへ連続適用でき、Grab 解放で保持を終了する | コンポーネントを掴んで `EntityRef` フィールドへ挿す際の暗黙親 Entity 変換（型厳密一致で fail-closed） |
| 既存のクリック `[Pick]` 方式（`RefBindPending` / `RefBindTarget` / `COMP_HEADER_PICK_REF` / `[Pick]` ボタン / `"Pick..."` 待機モード / 3D ワールドクリック `try_complete_world_ref_bind`）を完全に撤去・置換する（`Clr` ボタンによる参照クリアは維持） | ヒエラルキー行のグラブ＆ドロップによる Reparent（[s-906](s-906-hierarchy-grab-drop-reparent.md)） |
| 型・`ComponentRole`・`attached` / `enabled`・live 性・`read_only`（s-887）・Canvas 駆動 Driven ロック（s-884）を fail-closed 検証し、ローカル表示（保持中 ID のローカルチップ／レーザー先端状態＋適合参照フィールドのハイライト）を提供する | `protocol/`・`host-server/` ワイヤ変更、および認証・認可・SoftLease・CAS・ACL の緩和 |

## 完了条件

- [ ] `SpatialLensController` にパネル横断の `HeldRefGrab`（`Entity` / `Component`）と、バインディングからのグラブ開始／解放・Primary インタラクト適用 API が実装され、コンポーネントヘッダおよびヒエラルキー行の双方から ID を掴める単体テストが緑
- [ ] `HeldRefGrab` 保持中に適合する `EntityRef` / `ComponentRef` フィールドへ Primary インタラクトしたときのみ `InspectorAction::SetComponentField` が発行され、同一 Grab 保持中に複数フィールドへ連続適用できること、および参照フィールド上で Grab を離しても適用されないことのテストが緑
- [ ] 型不一致（`Entity`→`ComponentRef` / `Component`→`EntityRef`）・`ComponentRole` 不一致・role 制約あり時の `enabled == false`・Detach 済み Component・非 live Entity・`read_only` パネル・Canvas 駆動 Driven フィールドに対してすべて fail-closed 拒否するテストが緑
- [ ] 現行のクリック `[Pick]` 方式（`RefBindPending` / `COMP_HEADER_PICK_REF` / `[Pick]` ボタン / 3D レーザー Pick / `surface/` 各所の旧 `is_ref_bind_pending` 参照）が完全に撤去され、`Clr` ボタンのクリア機能および旧 `s15_dod_ui_ref_bind_*` 相当のシナリオテストが新方式へ更新されて緑
- [ ] Desktop（RMB で参照グラブ開始・RMB 保持中の LMB でパネル Primary インタラクト・RMB 解放で解除）および OpenXR（Grip で参照グラブ開始・Trigger でパネル Primary インタラクト・Grip 解放で解除、左右ハンド整合）双方で、参照グラブ対象上ではパネル本体 Grab を抑止し、パネル余白では従来どおりパネル本体 Grab が動くテストが緑
- [ ] ローカル視覚フィードバック（保持中 ID のローカル表示・レーザーカーソル種別・適合参照フィールドのハイライト／不適合の非強調）が描画プリミティブに反映されるテストが緑
- [ ] 複数枚共有インスペクター（パネル A で掴み → パネル B の参照フィールドへインタラクト適用）および同一パネル内（Entity A のコンポーネントを掴み → ヒエラルキーを Primary クリックして Entity B を開く → Entity B の参照フィールドへインタラクト適用）のテストが緑
- [ ] `architecture/current/10_client_app.md` の `spatial_lens/` および `world_ui/` 節を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/spatial_lens/binding.rs` · `client/app/src/spatial_lens/laser/cursor.rs`
- `client/app/src/spatial_lens/extract/{bindings.rs,inspector_fields/{component_field.rs,emit.rs},layout/{hierarchy_pane.rs,inspector_pane.rs},state/{ref_bind.rs,click.rs,click_component.rs,model.rs,selection.rs},tests.rs}`
- `client/app/src/spatial_lens/controller/{session.rs,tick.rs}` · `client/app/src/spatial_lens/shared_slot/sync.rs`
- `client/app/src/surface/desktop/{grab_laser/hold.rs,winit_handler/pointer.rs,app_frame/spatial_lens.rs}`
- `client/app/src/surface/xr/core/frame/{step.rs,grab_step.rs,lens_step.rs,laser_beams.rs}`
- `client/app/src/surface/desktop/winit_handler/redraw.rs` · `client/app/src/surface/xr/core/frame/ui_pack.rs`（旧 `is_ref_bind_pending` 参照の撤去）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/inspector-grab-ref-and-hierarchy-plan.md) · [s-904](s-904-hierarchy-node-collapse.md) · [s-906](s-906-hierarchy-grab-drop-reparent.md)
