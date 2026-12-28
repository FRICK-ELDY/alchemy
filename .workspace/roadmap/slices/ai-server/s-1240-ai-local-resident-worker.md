---
id: s-1240
slug: ai-local-resident-worker
status: planned
area: [ai-server, ai-inference, client]
depends_on: [s-1000, s-1002]
retires: [ai-server/local-elixir-relay]
---

# s-1240 — ローカル推論を常駐する Rust ワーカーに整理する

> 対応 Issue: [#1240](https://github.com/FRICK-ELDY/alchemy/issues/1240)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · 参照: [ai-server-plan.md](../../memo/ai-server-plan.md) · [01_repo_map.md](../../../0_doc/architecture/current/01_repo_map.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** AI への相談を続けて行っても、毎回モデルを読み直さずに応答が返る。

## 背景

- 同時 1 件のローカル中継に Elixir の `ai-server` を挟んでいる。
- `ai-server/lib/ai_server/backend/rust_port.ex` は要求ごとに推論プロセスを起動して終了させる。
- 推論は固定の選択肢から 1 語を選ぶ形で、プロンプトに答えの語が含まれている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ローカル用途では client から Rust ワーカーを直接起動し、モデルを常駐させる | サーバー提供型の AI サービス |
| 同意、入力の制限、取消、期限、サンドボックスを維持する | 推論品質の保証 |
| 応答の許可リスト検証を client 側で行い、ワーカーに親の環境変数を継承させない | — |
| 異常終了したワーカーを回収し、次の明示要求で復帰する | — |

## Phase

1. 構成の見直しと推論内容の位置づけを決める
2. 常駐ワーカーへの移行

## 引退条件と目標レビュー期日

- **引退対象**: `ai-server/local-elixir-relay`
- **引退条件**: client が直接起動する Rust ワーカーで、同意・入力制限・取消・期限・サンドボックス・応答の許可リスト検証・環境変数の非継承がテストで確認できること。
- **目標レビュー期日**: **`2027-03-31`**（期日までに条件未達なら、本スライスに延期理由と新期日を記録する）

## 完了条件

- [ ] 構成と推論内容の方針を本スライスに記録する
- [ ] 2 回目以降の要求でモデルを読み直さない
- [ ] 取消・期限・異常終了のテストが緑
- [ ] 許可リスト外の応答を拒否し、ワーカーが親の環境変数を継承しないテストがある
- [ ] [ai-server-plan.md](../../memo/ai-server-plan.md) を採用した構成に合わせて更新する
- [ ] [01_repo_map.md](../../../0_doc/architecture/current/01_repo_map.md)・[02_runtime_flows.md](../../../0_doc/architecture/current/02_runtime_flows.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑。`ai-server` を残す場合は `mix format` / `mix test` も緑にし、CI の対象に加える

## 主変更境界

- `ai-server/`
- `ai-inference/`
- `client/app/src/ai_consent/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
