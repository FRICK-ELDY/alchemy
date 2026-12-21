---
id: s-934
slug: desktop-tool-hotkeys-1-unequip-2-dev-tool
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-933]
---

# s-934 — Desktop モード 2 キー装備 / 1 キー装備解除（旧 U・Gizmo 数字キー整理）

> 対応 Issue: [#934](https://github.com/FRICK-ELDY/alchemy/issues/934)

**届ける結果（体感 1 文）:** Desktop モードで `2` キーを押すと Dev Tool を装備し、`1` キーを押すと装備解除（素手）でき、Inspector 表示中も含めて 3D Gizmo の数字キーと競合しない。

根拠: [common-tools-slice-plan.md](../../memo/common-tools-slice-plan.md)（Slice 2）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Desktop 入力所有時（Dash 閉・テキスト非編集中・修飾キーなし・非 synthetic・非 repeat・XR Emulator 非転送中）に、`Digit2`（`2` キー）で `CommonToolKind::DevTool` を明示 `equip`（Live 編集権限あり＆未スポーンなら黄色コーン Prefab をスポーン、既に装備中なら冪等に維持）し、`Digit1`（`1` キー）で明示 `unequip`（素手へ戻す）する | `3`〜`9` キーへの他ツール割当（2 種目以降の Common Tools 実装時に追加） |
| Spatial Lens（Inspector）表示中でも `1` / `2` キーは常にツール装備解除・Dev Tool 装備を優先する。旧 `keyboard.rs` の 3D Gizmo 数字ショートカット（`1=Translate / 2=Rotate / 3=Scale`）と旧 `U` キー（Dev Tool トグル）を撤去する（`X=World/Local`・`G=Snap` は維持） | Context Radial からの 3D Gizmo モード切替 UI（[s-935](s-935-common-tools-context-radial-equip-and-actions.md) で提供） |
| HUD トースト（`hud_toast.rs`）およびアイドル操作ヒント（`hud_help.rs` 等）の文言を `2` 装備 / `1` 装備解除と矛盾しない表現へ更新する | キーバインドのユーザー任意リマップ UI |
| XR Emulator 転送中（`forward_emu_input() == true`）の `1` / `2` キー挙動および Dash / Lens テキスト入力中の数字入力を壊さない | XR コントローラ入力の変更（[s-936](s-936-common-tools-xr-hand-equip-and-marker.md)） |

## 完了条件

- [ ] Desktop キー入力ハンドラで `Digit2` が `equip(CommonToolKind::DevTool)`、`Digit1` が `unequip()` を呼び出し、Dash 開時・テキスト編集中（Dash / Lens）・修飾キー押下時・key repeat・synthetic イベント時は発火しないことが単体テストで固定されている
- [ ] Inspector（Lens）表示中に `Digit1` / `Digit2` を押しても `gizmo_mode` を書き換えずにツール装備解除／Dev Tool 装備が優先され、旧 `KeyU` によるトグルと `Digit1`/`Digit2`/`Digit3` の Gizmo 切替が撤去されていることが単体テストで固定されている
- [ ] `2` キー連打（既に装備中）で意図せず装備解除されないこと、`1` キー連打（未装備）で不要なトーストや副作用が起きないことがテストで固定されている
- [ ] `hud_toast.rs`（および必要に応じ `hud_help.rs`）の文言が新キーバインドに更新されている
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/surface/desktop/winit_handler/keyboard.rs`
- `client/app/src/surface/desktop/app_frame/dev_tool.rs`（または `tools.rs`）
- `client/app/src/surface/desktop/{hud_toast.rs,hud_help.rs}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/common-tools-slice-plan.md) · [s-933](s-933-common-tools-core-and-dev-tool-migration.md) · [s-935](s-935-common-tools-context-radial-equip-and-actions.md)
