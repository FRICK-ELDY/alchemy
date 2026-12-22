---
id: s-984
slug: garden-handoff
status: planned
area: [client, docs]
surface: [desktop]
depends_on: [s-983, s-974]
---

# s-984 — 庭と共有ルームの入退室・復元ハンドオフ統一（garden-handoff）

> 対応 Issue: [#984](https://github.com/FRICK-ELDY/alchemy/issues/984)

**届ける結果（体感 1 文）:** 認証復元・入室・退出・ログアウトを繰り返しても、庭の入力や描画が本物の共有ワールドと混ざらない。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3・§6）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（C. 最初から触れる庭）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 復元中の操作完了・入室待機・取消・失敗・Live・Leave・再入室・ログアウト・終了における庭の入力・描画・一時資源の切替を単一の寿命管理へ統一する | 既存の認証・Manifest 検証・Live 判定・Save / Undo 契約の変更 |
| 復元成功時に結晶を掴んでいた場合は解放後に Home へ移り、入室開始時は庭の入力を止める | XR hotswitch の庭ハンドオフ（[s-995](s-995-xr-garden.md)） |
| 共有 Save / Undo に庭の状態が混入せず、遅着した庭の素材や入力が次の世界へ漏れない | |

## 完了条件

- [ ] 復元・入室待機・取消・失敗・Live・Leave・再入室・ログアウトを繰り返す自動テストで、入力二重所有・古い結晶・遅着素材の再表示・資源増加がないことを固定する
- [ ] 共有 Save / Undo に庭が入らないこと、既存の認証・Manifest・Live 判定が不変であることを確認する
- [ ] [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #984`

## 主変更境界

- `client/app/src/gateway_scene/`
- `client/app/src/surface/desktop/session_flow/`
- 既存 remount 境界

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-983](s-983-crystal-bridge.md) / [s-974](s-974-async-restore.md) · 次: [s-985](s-985-garden-scenery.md)
