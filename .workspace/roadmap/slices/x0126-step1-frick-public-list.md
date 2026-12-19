---
id: x0126
slug: step1-frick-public-list
status: done
---

# x0126 — Step1: FRICK public リスト入口（文言・レイアウト）

> **ID:** `x0126` · **slug:** `step1-frick-public-list` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[]`  
> **優先度:** オンボーディング入口（分散物語と初回動線）

体感 1 文: Step1 で「Official 三択カード」ではなく、`FRICK public` が並ぶ接続先リストと「新しい接続先を作る」から入れる。

根拠: [memo/step1-connection-profile.md](../memo/step1-connection-profile.md) 段 A · 現行 `SELECT SERVER OPERATOR` / `OFFICIAL SERVER`（`dash/worlds.rs` ほか）

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Step1 がリスト型（既定行 `FRICK public` + 住所 `frick-eldy.com`、バッジなし）+ Direct connect / 「新しい接続先を作る」になる | Recent の永続化（→ [x0128](x0128-connection-recent-profiles.md)） |
| 画面副題で「あとから Settings で変更できる」旨を出す（**文言のみ**。実体は [x0129](x0129-settings-connection-profile.md)） | Settings からの接続先編集 UI（→ x0129） |
| Federation は必須カードではなく Browse / Coming soon へ退避 | Federation 実接続 |
| 既定行 Connect で現行 `OperatorKind::Official` エンドポイント束が適用される | `OperatorKind` 識別子のリネーム；Advanced 4 欄（→ [x0127](x0127-connection-endpoints-advanced.md)） |
| かんたん 1 行（現行 `custom_host` / `expand_custom`）で Custom 接続できる | 4 本個別上書き；ヘルスチェック完成度 |

Server Operator（Settings・ローカル Host ゲート）は本スライス対象外（x007c）。

---

## 設計（要点）

```
Step1
  ├─ 見出し + 副題
  ├─ Direct connect（1 行）→ 「新しい接続先を作る」
  ├─ リスト: FRICK public（選択済み可）… Connect
  └─ Browse federation (Coming soon)
```

* 内部は当面 `Official` / `Custom` のまま。ラベルだけ `FRICK public` 等に差し替え
* 3 カード（Official / Federation / Custom）は廃止

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 + memo 相互リンク | **done** |
| 1 | Step1 `view` / hit: リスト + Direct connect + 文言 | **done** |
| 2 | Federation カード退避・単体ヒットテスト更新 | **done** |

## 完了条件

1. Step1 に `OFFICIAL SERVER` / 公式バッジが出ない。`FRICK public` と `frick-eldy.com` が見える。
2. Step1 表示時（初回 / サインアウト着地等。x007c: `operator_chosen` 済みコールドスタートは Step2 のまま）に、既定行から 1 アクションで Step2（auth）へ進める。
3. かんたん 1 行 Custom が従来どおり endpoints 展開して進める。
4. Federation 実接続を約束しない。副題の Settings 実体は x0129 まで未達でよい。

← [目次](../README.md) · [memo](../memo/step1-connection-profile.md) · 次 [x0127](x0127-connection-endpoints-advanced.md)
