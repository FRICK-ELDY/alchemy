---
id: x0127
slug: connection-endpoints-advanced
status: done
---

# x0127 — 接続先 Advanced: auth / world / assets / relay 個別

> **ID:** `x0127` · **slug:** `connection-endpoints-advanced` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0126]`  
> **優先度:** 自前拠点・分離デプロイ

体感 1 文: 「新しい接続先を作る」でかんたん 1 行に加え、Advanced から 4 本を個別指定でき、relay だけ別ホストにもできる。

根拠: [memo/step1-connection-profile.md](../memo/step1-connection-profile.md) 段 C · `Endpoints` / `expand_custom`（`operator_prefs.rs`）

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Advanced トグルで Auth / World / Assets / Relay の 4 欄を編集できる | Recent 一覧の永続 UI（→ [x0128](x0128-connection-recent-profiles.md)） |
| かんたん欄編集で 4 欄を `expand_custom` 相当に再展開する | Custom での `auth.` / `world.` サブドメイン自動想像（Official 専用のまま） |
| 4 欄を手編集したら個別モードになり、Connect 時はその 4 本を使う | Federation とのフォーム溶融；プロファイル JSON 貼り付け |
| HTTPS 同一オリジン展開でも **relay だけ別ホスト**を上書きできる | 共有リレー発見・課金・品質 SLA；4 URL ヘルスチェック完成度 |
| 現行選択の個別 `Endpoints` + 個別モード旗を prefs に保存し、再起動後も**その選択**が適用できる | Recent **一覧**の永続・複数プロファイル配列（→ [x0128](x0128-connection-recent-profiles.md)）；Settings 編集 UI（→ [x0129](x0129-settings-connection-profile.md)） |

---

## 設計（要点）

```
かんたん 1 行 ──expand_custom──► 4 欄プレビュー
                              └─ 手編集 1 つでも → 個別モード（Connect = 生 Endpoints）
```

* 身分の主は Auth（と World）。Relay は輸送面で差し替え可能、と UI 上でも混同しない
* Connect 前に 4 本プレビューを出す
* **prefs 境界:** x0127 = いま選んでいる 1 束（`Endpoints` + 個別モード旗。`custom_host` 展開と共存可）。x0128 = `profiles[]` 履歴。二重の「正本一覧」を作らない

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | prefs / state: 個別 `Endpoints` + 個別モード旗 | **done** |
| 2 | Advanced UI + プレビュー + relay 別ホスト経路 | **done** |
| 3 | 単体（展開・個別上書き・永続ラウンドトリップ） | **done** |

## 完了条件

1. Advanced で 4 本を指定して Connect すると、その URL 束が適用される。
2. 同一オリジン HTTP 3 本 + 別 relay は **単体で**「展開 → relay 上書き → prefs 往復 → `endpoints_for` / 適用結果」が期待どおりであること（実 WAN 接続は必須にしない）。
3. かんたん 1 行のみの経路は x0126 相当のまま壊さない。
4. サブドメイン自動想像を Custom に追加しない。

← [目次](../README.md) · [x0126](x0126-step1-frick-public-list.md) · 次 [x0128](x0128-connection-recent-profiles.md)
