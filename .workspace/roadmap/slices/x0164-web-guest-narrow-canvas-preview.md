---
id: x0164
slug: web-guest-narrow-canvas-preview
status: done
---

# x0164 — Web Guest 狭い描画入室（frame / snapshot → canvas）

> **ID:** `x0164` · **slug:** `web-guest-narrow-canvas-preview` · **status:** `done` · **area:** `[client, docs, ci]` · **surface:** `[web]` · **depends_on:** `[x015f, x0160]`  
> **Issue:** [#680](https://github.com/FRICK-ELDY/alchemy/issues/680)

体感 1 文: ライブ入室後、デモの frame / snapshot が canvas に見える。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · x0159「描画入室は次」· x0160 デモ opaque seed

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `?live=1` デモで `KIND_FRAME_DELTA` / snapshot の **opaque payload** を読み `<canvas>` に可視化する | フル Moore / Interest |
| demo bin seed（`demo-frame-1` / `demo-snap-1`）と表示ラベルが対応する | Room AEAD 開封・`RenderFrame` prost・host_sig |
| NarrowJoinBridge / protocol の opaque 透しを壊さない | WebGPU / `ui-wgpu` / assets CAS / 音声・edit |
| `alchemy_web_guest` に opaque → preview（label + RGB）契約と単体テスト | Chrome CI / 本番密封 Frame の正しい描画 |

## 完了条件

1. [x] `index.html` に `<canvas id="live-preview">` がある。
2. [x] `shell.js` が frame / snapshot の payload を読み canvas に描く（kind 待ちのみは不合格）。
3. [x] README に「OK = canvas に frame/snapshot ラベルが見える」手順がある。
4. [x] `opaque_payload_preview`（または同等）の Rust テストが緑。
5. [x] public-edge / live 関連 CI が緑。architecture は transport 不変なら更新不要で可。

## 実装メモ

- 可視化契約: UTF-8 lossy label（上限）+ payload ハッシュ RGB の帯（WebGPU なし）
- 本番 `RenderFrame` 経路は後続スライス

← [分割計画](../memo/web-guest-slice-plan.md) · [x015f](x015f-web-guest-live-wt.md) · [x0160](x0160-web-guest-live-demo-bin.md)
