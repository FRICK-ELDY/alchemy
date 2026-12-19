---
id: x0129
slug: settings-connection-profile
status: done
---

# x0129 — Settings から接続先を変更・編集

> **ID:** `x0129` · **slug:** `settings-connection-profile` · **status:** `done` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0128]`  
> **優先度:** 「あとから変更できる」副題の実体化

体感 1 文: Settings から接続先（FRICK public / Recent プロファイル）を切り替え・編集でき、Step1 副題の約束がログイン後も守られる。

根拠: [memo/step1-connection-profile.md](../memo/step1-connection-profile.md) 段 D · x0126 画面副題 · x0128 プロファイル

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Settings に現行接続先の表示と、プロファイル一覧からの切替がある | Federation Browse 実接続；プロファイル JSON / ディープリンク（memo 段 E・任意） |
| 表示名および Advanced 4 本の編集が x0127/x0128 と同じモデルでできる | 切替中セッションの無切断ホットスワップ必須（切替＝再認証／再 Step で可） |
| Step1 再選択（サインアウト着地等）と Settings が同じ prefs を見る | Server Operator ゲートの意味変更 |
| 副題どおり「あとから変えられる」が Settings から到達できる | リレー障害時の自動フォールバック製品ポリシー |

---

## 設計（要点）

```
Settings → Connection profile（接続先）
  ├─ Current: display_name + 4 URL 要約
  ├─ Switch: FRICK public | Recent…
  └─ Edit: かんたん / Advanced（x0127 と同型）
```

* 画面名は **Connection profile / 接続先**。Settings の **Server Operator**（ローカル Host ゲート・x007c）と別名・別セクションにする
* 切替時は endpoints 適用の既存 Desktop 権威経路を再利用（XR は委譲のまま）
* ログイン中切替の詳細（即 Leave か確認ダイアログか）は実装時に最小で決める

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | Settings 面: 現行表示 + 一覧切替 | **done** |
| 2 | 編集（x0127 UI 再利用）+ 適用ゲート | **done** |
| 3 | Step1 / Settings の prefs 一致テスト | **done** |

## 完了条件

1. Settings から別プロファイル（または FRICK public）へ切り替え、再適用できる。
2. Advanced 編集結果が prefs と Step1 Recent に反映される。
3. Federation 実接続・共有プロファイル形式を約束しない。

← [目次](../README.md) · [x0128](x0128-connection-recent-profiles.md) · [memo](../memo/step1-connection-profile.md)
