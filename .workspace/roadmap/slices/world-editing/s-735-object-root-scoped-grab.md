---
id: s-735
slug: object-root-scoped-grab
status: done
area: [shared-sim, host, client]
surface: [desktop, vr]
depends_on: [s-728]
---

# s-735 — ObjectRoot スコープ Grab（Grabbable と Collider の分離）

> 対応 Issue: [#735](https://github.com/FRICK-ELDY/alchemy/issues/735)

**届ける結果（体感 1 文）:** root に Grabbable・子の render に BoxCollider でも、同一 ObjectRoot 部分木なら掴め、**ObjectRoot 全体が動く**。

根拠: [resonite-like-slot-hierarchy-plan.md](../../memo/resonite-like-slot-hierarchy-plan.md)（W9）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5.1 / §5.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 同一 **ObjectRoot exclusive スコープ**（nearest-enclosing；入れ子 ObjectRoot 配下は切る）に有効 Grabbable と有効 BoxCollider があれば Grab 可 | ObjectRoot 外の祖先無制限 Collider スキャン；複合コライダ |
| **Grab／host Cuboid の移動対象は ObjectRoot**。当たり Size は exclusive 内（または Phase1 自身）の BoxCollider から読む。Collider 載体だけを動かして ObjectRoot を取り残さない | Rigidbody 質量・摩擦 |
| SoftLease／検疫を弱めない | Create 直後の Inspector POS／Epoch 即時保証；クロス Entity Mesh Ref（[s-733](s-733-cross-entity-component-ref.md)） |

## 完了条件

- [x] `entity_component_grabbable`（または後継）が ObjectRoot 部分木の分離配置で `true` になる単体テスト
- [x] host 投影が **ObjectRoot Entity を Cuboid／Grab 対象**にし、Size を子孫 BoxCollider から取る結合／単体テスト（Collider 載体のみ昇格して ObjectRoot が取り残されないこと）
- [x] ObjectRoot 境界外では Grab が立たない fail-closed テスト
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`client/shared-sim/src/scene_store/projection.rs`、`client/host-server/src/sim/mod.rs`（必要なら Grab 診断）

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-728](s-728-procedural-box-live-grab-host-sync.md) · [s-736](s-736-create-box-slot-hierarchy-macro.md)
