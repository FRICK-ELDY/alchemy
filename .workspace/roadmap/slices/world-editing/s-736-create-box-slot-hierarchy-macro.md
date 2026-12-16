---
id: s-736
slug: create-box-slot-hierarchy-macro
status: planned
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

- [ ] `PROCEDURAL_BOX_*` マクロ定数／連鎖が階層＋明示 Ref を表現するテストまたは文書
- [ ] Desktop Live（または同等）で +B → 見える・掴めるスモーク手順がスライス／Feel に書かれている
- [ ] ホスト採番 ID 待ちの連鎖契約が文書化されている
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## ホスト採番 ID 待ち（連鎖契約・概念）

1. `box` Empty Create → Commit で ID 取得
2. 子 `assets` / `view` Create（parent=`box`）→ 各 Commit
3. `mesh` / `material`（parent=`assets`）、`render`（parent=`view`）Create → Commit
4. 各 Slot へ Kind Attach；`render` の MeshRenderer に mesh／material の ComponentId を明示 Set
5. host 投影が **ObjectRoot（`box`）を Cuboid／Grab 対象**にし、Size は `render` の BoxCollider から読んで収束

## 主変更境界

`client/app/src/spatial_lens/inspector_edit.rs`、`client/app/src/bus/edit.rs`、必要なら extract／desktop

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-719](s-719-create-box-macro.md) · [s-734](s-734-explicit-mesh-renderer-refs.md) · [s-735](s-735-object-root-scoped-grab.md)
