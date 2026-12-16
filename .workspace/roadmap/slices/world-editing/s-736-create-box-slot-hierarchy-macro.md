---
id: s-736
slug: create-box-slot-hierarchy-macro
status: done
area: [client, shared-sim, host]
surface: [desktop, vr]
depends_on: [s-734, s-735, s-719]
---

# s-736 — Create Box（+B）を assets/view 階層マクロへ置換

> 対応 Issue: [#736](https://github.com/FRICK-ELDY/alchemy/issues/736)

**届ける結果（体感 1 文）:** +B が一発で Resonite 風の assets／view 階層を作り、見える・掴める Box になる。

根拠: [resonite-like-slot-hierarchy-plan.md](../../memo/resonite-like-slot-hierarchy-plan.md)（W10）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5.1 / §6.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 目標階層: `box(ObjectRoot+Grabbable)` / `assets` / `mesh(BoxMesh)` / `material(PBS)` / `view` / `render(MeshRenderer+BoxCollider)` | 同一 Proposal 原子化／SpawnPrefab local remap |
| Create Commit 連鎖後に Attach＋MeshRenderer 明示 Ref Set | 途中失敗／RATE 時の完全孤児掃除 |
| 置換後に [s-734](s-734-explicit-mesh-renderer-refs.md)／[s-735](s-735-object-root-scoped-grab.md) と同水準で見える・掴める | Sphere 等他プリミティブマクロ |

## 完了条件

- [x] `PROCEDURAL_BOX_*` マクロ定数／連鎖が階層＋明示 Ref を表現するテストまたは文書
- [x] Desktop Live（または同等）で +B → 見える・掴めるスモーク手順がスライス／Feel に書かれている
- [x] ホスト採番 ID 待ちの連鎖契約が文書化されている
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## ホスト採番 ID 待ち（連鎖契約）

1. Client は `EditCreateNode { name: "box", new_entity_id: 0, primitive_kind: EMPTY, … }` を put（`pending_procedural_box_macro_ops` に `BoxRoot` を **put 前**登録）
2. Host Accept Commit が `new_entity_id` を埋めて返す
3. Client `bus/edit` がローカル author の Commit を見て連鎖（**Create のみ** 6 提案 — 中間 Attach はしない。SharedControlRate 8/10s を超えないため）:
   - `box` → Create `assets`
   - `assets` → Create `view`
   - `view` → Create `mesh`（parent=`assets`）
   - `mesh` → Create `material`（parent=`assets`）
   - `material` → Create `render`（parent=`view`）
   - `render` → **1 EditBatch**: ObjectRoot＋Grabbable（`box`）／BoxMesh（`mesh`）／Material（`material`）／MeshRenderer＋BoxCollider（`render`）＋MeshRenderer 明示 ComponentRef
4. Host `sync_procedural_box_projection`（s-735）が **ObjectRoot（`box`）を Cuboid／Grab 対象**にし、Size は `render` の BoxCollider から読んで収束

Create 連鎖と最終バッチは別 Proposal（非原子）。途中失敗／RATE 時の孤児掃除は非保証。

## Desktop Live スモーク

1. Desktop Live セッションで Inspector 左ツールバー **+B**
2. Hierarchy に `box`／`assets`／`view`／`mesh`／`material`／`render` が並ぶこと
3. 見える（既定 half-extent `0.5`）・掴める（Desktop は RMB Grab；ObjectRoot が動く）ことを確認

← Feel: [feel_edit_experience.md](../../feel_edit_experience.md) 「プロシージャル Box」

## 主変更境界

`client/app/src/spatial_lens/inspector_edit.rs`、`client/app/src/bus/edit.rs`、必要なら extract／desktop

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-719](s-719-create-box-macro.md) · [s-734](s-734-explicit-mesh-renderer-refs.md) · [s-735](s-735-object-root-scoped-grab.md)
