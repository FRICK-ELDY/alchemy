---
id: s-700
slug: desktop-pov-f5-toggle
status: planned
area: [client]
surface: [desktop]
depends_on: []
---

# s-700 — F5 で POV（一人称／三人称）切替

> 対応 Issue: [#700](https://github.com/FRICK-ELDY/alchemy/issues/700)

**届ける結果（体感 1 文）:** F5 を押すたびに一人称視点と三人称視点を切り替えられる。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| F5 立ち上がりエッジで POV をトグル（一人称 ↔ 三人称オフセットカメラ） | VR 頭部トラッキングの再定義、シネマカメラ、Web |
| 三人称時も既存の look-capture / WASD Intent が操作主体を維持する | アバターメッシュ必須表示（メッシュ未配線時はリグ／プロキシで可） |
| 起動ヒントに F5 を記載 | 設定画面への永続必須化（ローカル状態で可） |

## 完了条件

- [ ] F5 でカメラモードが切り替わるテストまたは再現手順がある
- [ ] 三人称オフセットが文書化された定数である
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md)
