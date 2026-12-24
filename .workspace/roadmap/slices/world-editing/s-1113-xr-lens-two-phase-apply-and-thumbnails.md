---
id: s-1113
slug: xr-lens-two-phase-apply-and-thumbnails
status: planned
area: [app]
surface: [vr]
---

# s-1113 — XR パリティ補完（OpenXR Formula / Shader 2 フェーズ Apply とカタログサムネイルアトラス配線）

> 対応 Issue: [#1113](https://github.com/FRICK-ELDY/alchemy/issues/1113)  
> 親計画: [avatar-interaction-xr-voice-plan.md](../../memo/avatar-interaction-xr-voice-plan.md) · 参照: [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) · [s-992](../onboarding/s-992-catalog-thumbnails.md)

**届ける結果（体感 1 文）:** OpenXR（VR）空間内でも Desktop と同等に Formula / Shader テキストを仮想キーボードで編集して 2 フェーズ Apply（診断表示含む）でき、Dash の Home / MainHub カードにカタログサムネイルが表示される。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `surface/xr/core/frame/lens_step.rs` の独立 `SpatialLensController` から `SpatialLensCommand` 経由で Formula / Shader テキストの 2 フェーズ Apply（Phase A `EditSpawnPrefab` → ID リマップ → Phase B S13 `apply_batch`）を発行し、Commit 結果・エラー診断を XR 側コントローラへ還流させる | OpenXR 上の完全なハードウェアキーボード日本語 IME 実装や、Desktop 側 2 フェーズ Apply 仕様の破壊的変更 |
| Desktop と同一の fail-closed 制約（`read_only` / `EDIT_SCENE` 拒否、hotswitch yield 中の多重 Apply 抑止、不正テキスト時のシーン非変更）を XR 経路でも維持する | 未承認外部 URL からのサムネイル取得（`s-1116` 以降の許可台帳範囲外） |
| `surface/xr/wgpu_session/` で既存の `system_ui/catalog_thumbnails/`（512 KiB / `blake3` / PNG 寸法検証 / 64×64 LRU 最大 32 エントリ / `scope_epoch` クリア）を `SpatialLensGpu` のサムネイルアトラスへ配線し、ログアウト・接続切替・会員切替時に GPU アトラスを即時ゼロクリアする | WebGPU（Web Guest）向けサムネイル描画や、64×64 を超える高解像度サムネイルキャッシュ拡張 |

## 完了条件

1. `client/app/src/surface/xr/core/frame/lens_step.rs` およびセッションワーカー連携層に XR 向け Formula / Shader テキスト Apply コマンド送出と Commit／診断結果の還流チャネル（`formula_apply_commits` と同型）を配線する。
2. XR テキスト Apply テストを追加し、以下を検証する:
   - 正常な Formula / Shader テキスト Apply で 2 フェーズ Commit 完了通知が XR `SpatialLensController` へ返り、編集状態が整合すること。
   - 構文／型エラー時に診断メッセージが XR 側へ表示され、シーン変更が発行されないこと。
   - `read_only` 部屋・権限不足時に fail-closed 拒否され、`EditProposal` が送信されないこと。
3. `client/app/src/surface/xr/wgpu_session/{loop_run.rs,render.rs}` に `catalog_thumbnails` アトラス更新を接続し、XR Dash カード描画でサムネイル UV が有効になること、`scope_epoch` 変化（ログアウト・接続切替）で GPU アトラスがゼロクリアされること、未承認外部 URL へ HTTP 送信ゼロであることをテストで固定する。
4. Desktop 側の既存 `lens_step` / `catalog_thumbnails` テストを含め、`cargo test -p client` および `cargo clippy -p client --all-targets -- -D warnings` が緑である。
5. [現行コード地図: client/app](../../../0_doc/architecture/current/10_client_app.md) の XR パリティ未配線メモを更新する。

## 主変更境界

- `client/app/src/surface/xr/core/frame/lens_step.rs`・`client/app/src/surface/xr/core/tests.rs`
- `client/app/src/surface/xr/wgpu_session/{loop_run.rs,render.rs}`
- `client/app/src/spatial_lens/`・`client/app/src/system_ui/catalog_thumbnails/`・`client/app/src/bus/edit/commit_hooks.rs`・`client/app/src/scene/shared_state/state.rs`（Apply 還流の最小橋渡し）
- `.workspace/0_doc/architecture/current/10_client_app.md`

← [親計画](../../memo/avatar-interaction-xr-voice-plan.md) · [目次](../../README.md)
