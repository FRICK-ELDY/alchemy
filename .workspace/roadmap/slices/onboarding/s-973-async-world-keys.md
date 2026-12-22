---
id: s-973
slug: async-world-keys
status: done
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-972]
---

# s-973 — World 鍵取得の非同期化（async-world-keys）

> 対応 Issue: [#973](https://github.com/FRICK-ELDY/alchemy/issues/973)

**届ける結果（体感 1 文）:** World サーバーが応答しなくても、起動直後や接続先変更後に入口メニューを待たずに操作できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§4）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（A. 待たせない起動）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 起動初回および `apply_endpoints` による接続先変更時の同期 `jwks.refresh()` を表示経路から外し、バックグラウンドで取得する | 鍵検証の省略・緩和（鍵未取得時は検証を要するネットワーク操作を fail-closed で拒否する） |
| 定期更新との重複取得を防ぎ、接続先と世代を照合して古い応答を破棄する | Remember Me 復元の非同期化（[s-974](s-974-async-restore.md)） |
| 応答回復後の再取得で正常に検証可能状態へ復帰できる | 新規依存パッケージの追加 |

## 完了条件

- [x] `main.rs` および `scene/shared_state/endpoints_presence.rs` の同期 `jwks.refresh()` を非同期経路へ移し、UI 描画スレッドをブロックしない
- [x] 復元なしで World 応答を 10 秒保留した状態でも、入口メニューの操作と接続先切替が応答前に可能であることを確認する
- [x] A→B→A 切替時の遅着応答で別接続先の鍵が混線しないこと、鍵未取得時に検証を要する操作が成功しないこと、再取得で回復することをテストで固定する
- [x] [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を必要に応じて同一 PR で更新する
- [x] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #973`

## 主変更境界

- `client/trust/src/world_jwks/{mod,refresh,verify,tests}.rs`
- `client/app/src/main.rs`
- `client/app/src/scene/shared_state/endpoints_presence.rs`
- `client/app/src/boot_timing/{mod,model,tests}.rs`
- [`client.md`](../../../0_doc/architecture/client.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-972](s-972-boot-timing.md) · 次: [s-974](s-974-async-restore.md)
