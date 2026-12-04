# x0143 — Step1/Sign in 下バーから未実装タブを削除

> **ID:** `x0143` · **slug:** `lock-strip-prune` · **status:** `active` · **area:** `[client, system_ui, docs]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0142]`

体感 1 文: Server 選択と Sign in の下バーは `Home / Inventory / Exit` だけになり、ラベル位置も中央寄りになる。

根拠: ユーザー要望 · [x0142](x0142-chrome-float-gaps.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `Step1Operator` / `Step1FederationStub` / `Step2Auth` の locked strip から `Worlds` / `Streaming` / `My Shop` / `Market` を描かない | MainHub / Dash の実タブ構成変更 |
| locked strip は `Home` / `Inventory` / `Exit` のみ | ラベルの font metrics 自体の調整 |
| 下バーラベル rect を縦中央寄りにする | 上バーラベル配置の再設計 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | done |
| 1 | chrome / テスト | active |

## 完了条件

1. Server / Sign in 下バーに `Worlds` / `Streaming` / `My Shop` / `Market` が出ない。
2. `Home` / `Inventory` / `Exit` は残る。
3. clippy / 関連テスト Green。

## 触ったファイル

- `client/app/src/system_ui/dash/chrome.rs`
- `client/app/src/system_ui/mod.rs`
- `.workspace/roadmap/{README.md,slices/x0143-…}`

← [目次](../README.md) · [x0142](x0142-chrome-float-gaps.md)
