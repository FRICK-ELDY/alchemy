---
id: x0122
slug: xr-emulator-script
status: done
---

# x0122 — XR Emulator スクリプト再生・キャプチャ（P2）

> **ID:** `x0122` · **slug:** `xr-emulator-script` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[vr]` · **depends_on:** `[x0121]`  
> **優先度:** XR Emulator 本線 **P2**

体感 1 文: JSONL スクリプトを固定 dt で再生すると同一入力系列になり、キャプチャ PNG と合成 presence で bot 向け回帰ができる。

根拠: [xr-emulator-draft.md](../../0_doc/architecture/xr-emulator-draft.md) P2 · 前提 [x0121](x0121-xr-emulator.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `ALCHEMY_XR_EMU_SCRIPT` JSONL を仮想時刻（固定 dt）で再生し入力系列が決定的 | ネットワーク・host 物理を含む E2E 全体の決定性 |
| `capture` → `ALCHEMY_XR_EMU_CAPTURE_DIR` に両目 PNG（既存 `png`・新規依存なし） | 外部ソケットからのリアルタイム制御（P3 以降） |
| 合成 presence イベントで x0053 auto 経路を検証可能 | 秘密を流す制御面 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice（本ファイル） | **done** |
| 1 | スクリプトパーサ + 仮想時計 | **done** |
| 2 | キャプチャ PNG | **done** |
| 3 | 合成 presence | **done** |

## 完了条件

1. 同一スクリプト・同一 dt で入力サンプル系列が一致する。
2. `capture` 行で PNG が出力される。
3. 認証経路に触れない。

← [目次](../README.md) · [x0121](x0121-xr-emulator.md) · [draft](../../0_doc/architecture/xr-emulator-draft.md)
