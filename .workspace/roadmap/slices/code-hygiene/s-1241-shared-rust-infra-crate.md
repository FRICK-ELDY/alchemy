---
id: s-1241
slug: shared-rust-infra-crate
status: planned
area: [relay, wt-gateway, host, client, ci]
depends_on: [s-1207]
---

# s-1241 — JWKS キャッシュと metrics サーバーを共通化する

> 対応 Issue: [#1241](https://github.com/FRICK-ELDY/alchemy/issues/1241)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [01_repo_map.md](../../../0_doc/architecture/current/01_repo_map.md)

**届ける結果（体感 1 文）:** 認証鍵の取得や監視の仕組みが 1 か所にまとまり、修正が全体に行き渡る。

## 背景

- JWKS キャッシュが `client/trust`、`client/host-server`、`relay-agent`、`wt-gateway` にある。
- 手書きの metrics 用 HTTP サーバーが `client/host-server`、`client/app`、`relay-agent` にある。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 共通部分を Apache-2.0 側のクレートに置く | 各サービスの固有ロジックの統合 |
| Apache-2.0 のクレートから MPL-2.0 のコードへ依存しない | — |
| 既存の検証と待受制限を維持する | wasm32 での利用 |

## 設計方針

- `protocol/` は wasm32 でも使われるため、HTTP を伴う共通処理は `protocol/` とは別のネイティブ専用クレートに置く。
- 共通実装は Apache-2.0 側の `relay-agent` と `wt-gateway` の実装をもとにする。MPL-2.0 側のコードを Apache-2.0 側へ移す場合は、着手前に権利者の承認を得る。
- 新しいクレートの置き場所を決め、ライセンス境界の検査と CI の対象に加える。

## 完了条件

- [ ] JWKS キャッシュと metrics サーバーが共通実装を使う
- [ ] ライセンス境界を満たし、共通クレートが PR Hygiene と CI の対象になる
- [ ] 各利用者の既存テストが緑
- [ ] [01_repo_map.md](../../../0_doc/architecture/current/01_repo_map.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[11_host_server.md](../../../0_doc/architecture/current/11_host_server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/trust/src/world_jwks/`
- `client/host-server/src/room_token/jwks.rs`
- `relay-agent/src/agent_state.rs`
- `wt-gateway/src/ticket.rs`
- `client/host-server/src/metrics/server.rs`
- `client/app/src/metrics.rs`
- `relay-agent/src/metrics.rs`
- `.scripts/check-pr-hygiene.sh`
- `.github/workflows/rust-ci.yml`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
