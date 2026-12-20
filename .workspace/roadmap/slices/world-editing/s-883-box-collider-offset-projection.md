---
id: s-883
slug: box-collider-offset-projection
status: planned
area: [protocol, shared-sim, host, client]
surface: [desktop, vr]
---

# s-883 — BoxCollider の Offset フィールド追加と OBB 投影・掴み判定対応

> 対応 Issue: [#883](https://github.com/FRICK-ELDY/alchemy/issues/883)

**届ける結果（体感 1 文）:** `BoxCollider` にローカル中心オフセット（`Offset`）を設定でき、オフセットされた箱型コライダーに対してレイ照射・掴み・物理判定が正確に当たる。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `BoxCollider`（`ComponentKind = 8`）へ `BOX_COLLIDER_OFFSET`（`800`, `F32x3`, default `[0.0, 0.0, 0.0]`）を追加し、非有限値や範囲外入力を fail-closed 拒否する | コライダーのローカル回転オフセットや複合コライダー形状の結合 |
| `SceneStore` の Collider Projection（`ColliderAssetView` 等）およびレイヒット／掴み判定・物理投影へローカル `Offset`（ノードのワールド回転・スケールを適用した中心オフセット）を反映する | `Canvas` からの自動固定（Drive）ロジック（[s-884](s-884-canvas-box-collider-ref-and-drive.md)） |
| 既存の `BOX_COLLIDER_SIZE`（`65`）および `Offset` 未設定エンティティとの後方互換（未設定時は `[0.0, 0.0, 0.0]` として既存挙動と完全一致） | `SphereCollider` 等ほかコライダーへの `Offset` 横展開（必要時に別スライス） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs` と `protocol/src/edit_field/{mod.rs,known.rs,band_checks.rs}` に `BOX_COLLIDER_OFFSET = 800` の定数・エンコード／デコード検証が追加され、NaN / Inf / 極端な値が fail-closed で拒否される
- [ ] `client/shared-sim/src/scene_store/components/physics/colliders/box_collider.rs` に `Offset` `FieldSpec` が登録され、Inspector から表示・編集できる
- [ ] `client/shared-sim/src/scene_store/projection/` および `client/host-server/`・`client/app/` の OBB レイ判定・掴み判定・物理投影がローカル `Offset` を考慮し、オフセット無しの既存テストがすべて回帰なし
- [ ] `Offset` に非ゼロ値（例: `[0.5, 0.0, 0.0]`）と親の回転・スケールを組み合わせたユニットテスト（ヒット位置・掴み判定・fail-closed 検証）が緑
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)（`BOX_COLLIDER_OFFSET` 帯域）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`BoxCollider` 投影仕様）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{mod.rs,known.rs,band_checks.rs}`
- `client/shared-sim/src/scene_store/components/physics/colliders/box_collider.rs`
- `client/shared-sim/src/scene_store/projection/`
- `client/host-server/src/sim/` · `client/app/src/scene/`

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-884](s-884-canvas-box-collider-ref-and-drive.md)
