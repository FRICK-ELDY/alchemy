---
id: s-972
slug: boot-timing
status: planned
area: [client, docs]
surface: [desktop, vr]
---

# s-972 — 起動区間計測（boot-timing）

> 対応 Issue: [#972](https://github.com/FRICK-ELDY/alchemy/issues/972)

**届ける結果（体感 1 文）:** 起動からメニュー操作可能・庭操作可能までの区間別時間を分離計測でき、何を待っているかを実測値で判断できる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§4）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（A. 待たせない起動）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| プロセス起動（`T0`）・設定／Vault・運営照合／復元・JWKS・GPU 初期化・初回 present（`T_present`）・メニュー操作可能時点（`T_menu`）を同じ時計で分離計測できる | 起動順の変更や非同期化そのもの（後続 [s-973](s-973-async-world-keys.md)・[s-974](s-974-async-restore.md)） |
| 庭の追加後に `T_touch` も同じ時計で計測できる拡張点を用意する | 外部分析サービス・テレメトリ送信の導入 |
| 欠測を `0` 秒と誤記録しない | 新規依存パッケージの追加 |
| 計測ログに資格情報・入力内容・接続履歴を含めない | |

## 完了条件

- [ ] `main.rs`・`surface/desktop/{run,winit_handler/lifecycle,gpu}.rs`・初回入力処理に区間計測ポイントを入れ、`T0` / `T_present` / `T_menu` と各準備区間を分離出力できる
- [ ] release ビルドで初回相当・再訪（復元あり）を別々に再現し、通常・オフライン・応答 10 秒保留の条件で計測手順と基準値（端末条件・p50/p95/最悪値・暫定予算 2 秒の採否）を記録する
- [ ] 欠測時に `0` 秒扱いしないこと、および出力に資格・入力内容・接続履歴が含まれないことをテストで固定する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #972` を記載する

## 主変更境界

- `client/app/src/main.rs`
- `client/app/src/surface/desktop/{run,winit_handler/lifecycle,gpu}.rs`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（変更時）

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 次: [s-973](s-973-async-world-keys.md)
