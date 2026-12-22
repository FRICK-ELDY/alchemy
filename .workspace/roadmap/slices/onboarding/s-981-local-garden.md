---
id: s-981
slug: local-garden
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-972, x007d]
retires: [clear-only-onboarding]
---

# s-981 — ローカル起動空間「錬成の庭」最小描画（local-garden）

> 対応 Issue: [#981](https://github.com/FRICK-ELDY/alchemy/issues/981)

**届ける結果（体感 1 文）:** ネットワークや追加アセットを待たず、起動直後の未入室画面に夜明けの空と小さな島・結晶・台座がメニューの奥に広がる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§2・§4・§6）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（C. 最初から触れる庭）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Client 同梱の単純形状と色だけで小島・結晶・台座を描画し、メニューより奥に表示する（`gateway_scene/` 新設） | 庭のインタラクション（[s-982](s-982-crystal-touch.md)・[s-983](s-983-crystal-bridge.md)） |
| 共有ワールドの `empty_shell`（[x007d](../x007d-live-manifest-mesh-remount.md)）とは別の寿命で管理し、Join / Host 時は非表示、失敗時は復帰する | 遠景・粒子・高負荷装飾（[s-985](s-985-garden-scenery.md)）や外部 GLB 取得 |
| 庭の描画初期化に失敗しても軽量な背景とメニューだけで続行できる | 共有 SceneStore・Zenoh・host 起動・音声送信との接続 |

## 引退条件と目標レビュー期日（`clear-only-onboarding`）

- [x007d](../x007d-live-manifest-mesh-remount.md) の「未入室はクリア色のみ」という通常表示を置換する（軽量フォールバックと共有 `empty_shell` は維持）。
- **引退条件**: 庭の完全隔離（HTTP / Zenoh / host / 共有 Entity ゼロ）と起動予算維持を確認すること。
- **目標レビュー期日**: **2027-03-31**。

## 完了条件

- [ ] `client/app/src/gateway_scene/` を新設し、同梱の単純形状のみで未入室時の小島・結晶・台座を描画する
- [ ] ネットなし・追加素材なしで見えること、庭由来の HTTP / Zenoh / host 起動 / 共有 Entity がゼロであること、入室後に庭の draw が残らないことをテストで固定する
- [ ] 描画初期化失敗時にメニュー操作へフォールバックできることを確認する
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #981`

## 主変更境界

- `client/app/src/gateway_scene/`（新設）
- `client/app/src/surface/desktop/gpu.rs`・`client/app/src/mesh/`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-972](s-972-boot-timing.md) · 次: [s-982](s-982-crystal-touch.md)
