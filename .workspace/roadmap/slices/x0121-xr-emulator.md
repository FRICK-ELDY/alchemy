---
id: x0121
slug: xr-emulator
status: done
---

# x0121 — XR Emulator 起動・対話入力（P1）

> **ID:** `x0121` · **slug:** `xr-emulator` · **status:** `done` · **area:** `[client, docs, ci]` · **surface:** `[vr, desktop]` · **depends_on:** `[x0120]`  
> **優先度:** XR Emulator 本線 **P1**

体感 1 文: Linux で `client --xremulator` を起動すると OpenXR 無しで XR 操作（Dash / レーザー / Grab / 移動）を Desktop companion 上で再現できる。

根拠: [xr-emulator-draft.md](../../0_doc/architecture/xr-emulator-draft.md) P1 · 前提 [x0120](x0120-xr-frame-core.md) · 後続 [x0122](x0122-xr-emulator-script.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Cargo feature `xr-emulator`（既定 OFF）と `--xremulator` / `ALCHEMY_XR_EMULATOR=1` | OpenXR loader をロードしない（feature 付きビルドのみ） |
| `SurfaceKind::XrEmulator` → `EmuBackend` + Desktop companion（スレッド構成は実機と同じ） | スクリプト再生・決定的キャプチャ（→ x0122） |
| Desktop device 共有（案 A）で eye テクスチャを blit（side-by-side） | 実 HMD 性能・conformance |
| 対話入力（マウス / WASD / M / B·Y 等）。`vr_active`∧emulator 時は Desktop 既存バインド無効・F8 のみ共通 | 認証バイパス・テスト用 Token |
| CI で feature 有無の両方 `cargo check` / `clippy` | lavapipe 描画スモーク |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice（本ファイル） | **done** |
| 1 | feature / CLI / `choose` / `run_xr_with_companion` 配線 | **done** |
| 2 | `EmuBackend` + GPU handoff + blit | **done** |
| 3 | `EmuInputState` 対話入力 | **done** |
| 4 | CI feature 二重 check | **done** |

## 完了条件

1. `cargo build --features xr-emulator` した client が `--xremulator` で起動し、READY 後にエミュレータ表示へ移る。
2. F8 でエミュレータ ↔ Desktop が往復する（実機と同じ gate）。
3. 認証・Zenoh 正本（Desktop）を変更しない。

← [目次](../README.md) · [x0120](x0120-xr-frame-core.md) · [draft](../../0_doc/architecture/xr-emulator-draft.md)
