---
id: s-885
slug: grabbable-canvas-interaction
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-884]
---

# s-885 — 共有 Canvas + BoxCollider + Grabbable の掴み操作と UI 操作の両立

> 対応 Issue: [#885](https://github.com/FRICK-ELDY/alchemy/issues/885)

**届ける結果（体感 1 文）:** `Canvas` + `BoxCollider`（Canvas 駆動）+ `Grabbable` を付けたワールド UI パネルを、Desktop / VR 双方で掴んで自由に移動・回転しつつ、パネル上のボタンやスライダーも誤爆なく操作できる。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ルーム共有 `SceneStore` 上の `ObjectRoot` + `Canvas` + `BoxCollider`（Canvas 駆動）+ `Grabbable` パネルを Desktop / OpenXR の既存 Grab 経路で掴み移動・回転・距離調整できる | インスペクター自身の Slot 化（[s-886](s-886-scene-inspector-shared-slot.md)） |
| `Canvas` の UI インタラクション（`Button` / `Checkbox` / `Slider` / `ScrollRect` のクリック・ドラッグ）と `Grabbable` 掴み入力（Grab ボタン vs Primary トリガー／UI 要素ヒット時の優先制御）が競合せず意図通りに振り分けられる | 複数人による同一パネルの同時掴み合意（既存 SoftLease / Grab 契約に従う） |
| 掴み移動中に `Canvas` の描画ポーズと 2D ヒット OBB が遅れず追従し、離した位置・回転が他クライアントへ権威同期される | `RigidBody` を伴う物理落下・衝突挙動の専用最適化 |

## 完了条件

- [ ] `Canvas` + 駆動 `BoxCollider` + `Grabbable` を持つ共有エンティティに対し、Desktop（Grab 入力）と OpenXR（Grip / Grab 入力）の双方で掴み・移動・回転・リリースが動作する
- [ ] UI 操作入力（Primary クリック／ドラッグ）と Grab 入力の優先順位・排他ルールが `client/app/src/world_ui/` および `client/app/src/surface/{desktop,xr}/` で一元化され、掴み中に意図しない UI ボタン発火やスライダー誤操作が起きない
- [ ] 掴み中・リリース後のパネルポーズ変化に `UixEngine` の OBB ヒット判定・描画変換が即座に追従するテストが緑
- [ ] `Canvas` の `width_m` / `height_m` 変更後も、駆動された `BoxCollider` の範囲全体で掴み判定が正しく一致する回帰テストが緑
- [ ] `architecture/current` を同一 PR で更新する: [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（`world_ui` × Grab 入力調停）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/world_ui/`
- `client/app/src/surface/desktop/`（`grab_laser` / `winit_handler` / `app_frame`）
- `client/app/src/surface/xr/core/frame/{lens_step.rs,ui_pack.rs}`
- 本スライスでは `host-server` を変更しない（掴み移動は既存の Transform 編集経路を使う）

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-884](s-884-canvas-box-collider-ref-and-drive.md) · [s-886](s-886-scene-inspector-shared-slot.md)
