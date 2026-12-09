---
id: s-550
slug: settings-category-nav
status: done
area: [client]
surface: [desktop, vr]
depends_on: [x00fb, x0129]
---

# s-550 — Settings を左ペイン（カテゴリ切替）の 2 ペイン構成にする

> 対応 Issue: [#550](https://github.com/FRICK-ELDY/alchemy/issues/550)

**届ける結果（体感 1 文）:** ダッシュメニューの Settings で、左のカテゴリボタンを押すと、その項目だけが右側に並び、目的の設定を探しやすくなる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 左ペインのカテゴリボタンで右ペインの内容が切り替わる | カテゴリの最終デザイン・並び順の調整 |
| 切替時にスクロール位置とテキスト入力フォーカスをリセットする | カテゴリ選択の永続化（再起動後の記憶） |
| 既存の Settings 項目（Apply / Use / Laser nudge / Voice 操作 など）の動作は変えない | Desktop↔XR 間でのカテゴリ同期（カテゴリはサーフェスローカル） |
| 描画されたボタン矩形と、対応するヒット矩形が一致する | XR 側の見た目の検証 |

## カテゴリ

| 順 | カテゴリ | 中身 |
|:---|:---|:---|
| 1 | Locomotion | 移動速度・ターン・VR Hotswitch |
| 2 | Laser | ShowInDesktop・Reset・各パラメータ |
| 3 | Voice | Talk mode・Mic test・入出力デバイス |
| 4 | Connection | Connection profile（Switch / Edit / Advanced） |
| 5 | Server Operator | ローカルホストの切替と状態 |
| 6 | Safety | 最近の参加者の通報 |
| 7 | Debug | Hierarchy (Epoch)・Tape X-Ray・Advanced room |

## 完了条件

- [x] 左ペインの全カテゴリに切替ヒットがあり、切替後に対応する項目のヒットが出る
- [x] カテゴリ切替でスクロールがリセットされる
- [x] `cargo test --manifest-path client/app/Cargo.toml system_ui` が通る
- [x] 既存の Settings 関連テストを新レイアウトに合わせて更新し、通る
