---
id: s-698
slug: context-scale-mode-toggle
status: in_progress
area: [client]
surface: [desktop, vr]
depends_on: []
---

# s-698 — Context Scale＝ユーザースケールモード（Resonite 風）

> 対応 Issue: [#698](https://github.com/FRICK-ELDY/alchemy/issues/698)

**届ける結果（体感 1 文）:** Context の Scale を ON にすると、何も掴んでいない両手で自分の大きさを変えられる。オブジェクトを両手で掴んでいるときは自分ではなく物が拡縮する。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md) · Resonite Scale tool

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Context radial に **Scale** トグルがある（ON/OFF が見える） | Create New / Destroy / Gizmo Options など Dev Tool 全項目 |
| トグル **ON** かつ **Grab 無し**のとき、XR 両手距離で **UserRoot（自身）** uniform Scale | Desktop Ctrl+ホイールの入力本体詳細は [s-699](s-699-desktop-ctrl-scroll-self-scale.md) |
| トグル **ON** のとき Desktop Ctrl+ホイールで自身 Scale 可／**OFF** では不可（[s-699](s-699-desktop-ctrl-scroll-self-scale.md) と同一 `scale_mode`） | ON 時以外の代替スケール UI（スライダー必須化） |
| **オブジェクト両手 Scale**（[s-697](s-697-xr-bimanual-grab-scale.md)）中はユーザースケールを止め、物の拡縮を優先 | 両手距離のデッドゾーン／ヒステリシス数値のピン止め |
| トグル **OFF** では XR 空両手距離でも自身 Scale しない | 他者視点のフルアバタースキニング再計算 |
| `user_scale` を XR `floor_model`／Desktop **足ピボット眼高**（[s-699](s-699-desktop-ctrl-scroll-self-scale.md)）／移動 Intent 倍率に結線 | 移動 Intent が host `MAX_MOVE_MAGNITUDE=2` を超えること（視覚スケール比との完全一致）；Desktop の眼中心 `S(1/s)*view`（廃止） |

## 完了条件

- [x] Context 項目の追加とトグル状態の単体テストがある
- [x] XR: scale_mode ON + 非 Grab + 両手距離 → UserRoot Scale のゲート／計算テストがある
- [x] held_grab 中はユーザースケールが発火しないテストがある
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 実装メモ

- 共有 `scale_mode: bool`（Desktop / XR、UI 閉じても維持）— Desktop Ctrl 自身 Scale と XR 空両手の共通ゲート
- オブジェクト Scale（s-697）はゲートしない（並存）。排他は「Grab 中は user scale 抑止」のみ
- Desktop Ctrl+ホイール本体は [s-699](s-699-desktop-ctrl-scroll-self-scale.md)；本スライスはトグル＋ゲート契約＋ XR 空両手

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-699](s-699-desktop-ctrl-scroll-self-scale.md)
