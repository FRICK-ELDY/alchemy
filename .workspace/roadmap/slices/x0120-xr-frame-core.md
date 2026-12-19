---
id: x0120
slug: xr-frame-core
status: done
---

# x0120 — XR FrameCore 切り出し（エミュレータ P0）

> **ID:** `x0120` · **slug:** `xr-frame-core` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[vr]` · **depends_on:** `[x0053, x00f5]`  
> **優先度:** XR Emulator 本線 **P0**（挙動不変リファクタ）

体感 1 文: OpenXR I/O とフレームロジックを分離し、合成入力で XR 操作ロジックを Linux CI でも回帰できるようにする（見た目は変えない）。

根拠: [xr-emulator-draft.md](../../0_doc/architecture/xr-emulator-draft.md) P0 · 後続 [x0121](x0121-xr-emulator.md) / [x0122](x0122-xr-emulator-script.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `XrInputSample` + `XrFrameCore::step` を OpenXR 非依存に切り出す | `--xremulator` / feature `xr-emulator`（→ x0121） |
| OpenXR 経路の観測可能な挙動は変えない（実機 14 項は PR チェックリスト） | スクリプト再生・キャプチャ・合成 presence（→ x0122） |
| 合成 `XrInputSample` のユニットテストが GPU / OpenXR 無しで通る | OpenXR conformance・描画品質 |
| OpenXR 型・swapchain・loader は backend（`wgpu_session`）側に残す | 認証・Token・検証経路の変更 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 + draft 採番 | **done** |
| 1 | `XrInputSample` / `XrFrameCore` / `XrBackend` 骨格 | **done** |
| 2 | `wgpu_session` をサンプル → step → 提出に再配線 | **done** |
| 3 | ユニットテスト + Ready PR（実機チェックリスト） | **done**（実機 14 項は PR #403 マージ前ゲート） |

## 完了条件

1. `surface/xr/core.rs`（＋ sample / backend 骨格）が存在し、`wgpu_session` のロジック部が `XrFrameCore::step` を呼ぶ。
2. 合成入力のユニットテストが `cargo test -p client` で通る（`cargo test --workspace` でも走る）。
3. 認証・署名・Room Token 経路に差分がない。
4. roadmap / draft 更新、Ready PR に P0 実機回帰 14 項を貼付。

## 触ったファイル

- `client/app/src/surface/xr/{sample,core,backend,mod,wgpu_session}.rs`
- `.workspace/roadmap/` · `xr-emulator-draft.md` · `.github/workflows/rust-ci.yml`

← [目次](../README.md) · [draft](../../0_doc/architecture/xr-emulator-draft.md)
