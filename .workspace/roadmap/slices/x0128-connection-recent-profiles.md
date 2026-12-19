---
id: x0128
slug: connection-recent-profiles
status: done
---

# x0128 — 接続先 Recent（プロファイル一覧の永続）

> **ID:** `x0128` · **slug:** `connection-recent-profiles` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0126, x0127]`  
> **優先度:** Step1 再表示時の動線（サインアウト着地など）

体感 1 文: 一度繋いだ接続先が Recent に残り、表示名と 4 本セットから再 Connect / 削除できる。`FRICK public` はプリセット行として常に（または復元可能に）並ぶ。

根拠: [memo/step1-connection-profile.md](../memo/step1-connection-profile.md) 段 B · x0127 の `Endpoints` 保存 · [x007c](x007c-worlds-catalog-join-host.md)（`operator_chosen` 済みコールドスタートは Step2）

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| 成功した接続先が Recent に表示名 + endpoints 4 本で残る | Settings からの詳細編集（→ [x0129](x0129-settings-connection-profile.md)） |
| Recent 行から再 Connect / 削除できる | Federation ディレクトリ・相互認証 |
| `FRICK public` はプリセットとしてリストに出る（削除可なら復元手段あり） | 削除ポリシーの最終 UX（実装時に決めてよい） |
| **Step1 再表示時**（初回・サインアウト着地等）は preset + Recent。x007c の「コールドスタート → Step2」は維持 | 毎回のアプリ起動で Step1 を出すこと；プロファイルの公開・共有 URL |

プロファイルの識別は主に **Auth URL**（衝突時は表示名または id）。Server Operator とは別。

---

## 設計（要点）

```
Connect 成功 → prefs に profile { id, display_name, endpoints, last_used }
Step1 リスト = [FRICK public preset] + Recent（新しい順など）
```

* x0127 個別モードで作った束もそのまま Recent に載る
* 秘密（refresh 等）はプロファイルに載せない（既存 vault 方針）

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | prefs スキーマ: profiles 配列 + 読み書き | **done** |
| 2 | Step1 リストを preset + Recent に配線 | **done** |
| 3 | 削除 / 再 Connect / 単体 | **done** |

## 完了条件

1. Custom（かんたんまたは Advanced）で繋いだあと prefs に残り、**Step1 再表示**（サインアウト着地等）または Settings（x0129）から同じ 4 本で再接続できる。コールドスタート着地を Step1 に変えない（x007c）。
2. `FRICK public` が初回動線として残る（または同等の復元）。
3. プロファイルに refresh 秘密を直書きしない。

← [目次](../README.md) · [x0127](x0127-connection-endpoints-advanced.md) · 次 [x0129](x0129-settings-connection-profile.md)
