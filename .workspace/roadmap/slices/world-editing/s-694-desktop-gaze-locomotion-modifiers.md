---
id: s-694
slug: desktop-gaze-locomotion-modifiers
status: planned
area: [client]
surface: [desktop]
depends_on: []
---

# s-694 — Desktop 視線方向 WASD + Shift 加速 + Z 半速トグル

> 対応 Issue: [#694](https://github.com/FRICK-ELDY/alchemy/issues/694)

**届ける結果（体感 1 文）:** W で視線の先へ進み、S で視線の先から引き、Shift で速く、Z で半速に落とせる。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| look-captured かつ Dash 非オープン時、W/S が現在の `CameraLook`（yaw + pitch）に沿った前進／後退になる | XR スティックの速度曲線再設計・Web Guest 操作 |
| A/D は水平 strafe（視線の right ベクトルの水平成分） | 歩行モード物理・地面拘束の新規導入 |
| Shift 押下中は移動速度が既定より大きい（倍率は定数で文書化） | 設定 UI への露出・永続プロファイル必須化 |
| Z キーの立ち上がりエッジで「半速モード」をトグルし、ON 中は移動速度が ½ | ホスト権威の速度フィールド新設（クライアント Intent 倍率で足りる範囲） |

## 完了条件

- [ ] 視線に pitch を付けた状態で W が上下成分を含む `MoveIntent` になる単体テストがある
- [ ] Shift 加速と Z 半速トグルが同時適用規則（半速は加速後に ½、など）とともにテストされる
- [ ] 起動ヒント／HUD に操作が反映される
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [feel_edit_experience](../../feel_edit_experience.md)
