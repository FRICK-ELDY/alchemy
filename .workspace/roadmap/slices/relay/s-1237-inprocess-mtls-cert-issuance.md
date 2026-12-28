---
id: s-1237
slug: inprocess-mtls-cert-issuance
status: planned
area: [relay, world]
retires: [relay-agent/openssl-cli, world-server/openssl-cli]
---

# s-1237 — mTLS 証明書の発行をプロセス内処理にする

> 対応 Issue: [#1237](https://github.com/FRICK-ELDY/alchemy/issues/1237)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 入室時の証明書発行が速くなり、一時ファイルや外部コマンドに頼らずに済む。

## 背景

- `world-server/lib/world/mtls_issuer.ex` と `relay-agent/src/csr_signer.rs` は発行のたびに一時ファイルを作って `openssl` を起動する。
- シリアル番号に時刻を使っている。
- relay-agent は発行全体を 1 つのロックで直列化している。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| CSR の検証と証明書の発行をプロセス内で行う | CA の運用方式の変更 |
| シリアル番号を乱数にし、有効期間、subject、証明書拡張（basicConstraints・keyUsage・extendedKeyUsage）の規則を維持する | CSR に含まれる拡張の引き継ぎ |
| CA 鍵をログや一時ファイルに出さない | — |
| 新規依存は着手前に人承認を得る | — |

## Phase

1. relay-agent を `rcgen` などに置き換える。開発用 CA が RSA なので、RSA で署名できる構成を選ぶか、CA 鍵の方式を合わせて移行する
2. world-server を Hex の `x509` か Rust Port 方式に置き換える

## 引退条件と目標レビュー期日

- **引退対象**: `relay-agent/openssl-cli`、`world-server/openssl-cli`
- **引退条件**: プロセス内で発行した証明書が既存の mTLS 接続と ACL の検証を通ること。
- **目標レビュー期日**: **`2027-03-31`**（期日までに条件未達なら、本スライスに延期理由と新期日を記録する）

## 完了条件

- [ ] 採用する依存について人承認を記録する
- [ ] OpenSSL CLI の呼び出しがなくなる
- [ ] 不正な CSR を拒否し、発行した証明書で mTLS 接続できるテストがある
- [ ] 発行した証明書の拡張が現行と同じであることを確かめるテストがある
- [ ] [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[world-server.md](../../../0_doc/architecture/world-server.md)・[relay-server.md](../../../0_doc/architecture/relay-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` と `mix format` / `mix test` が緑

## 主変更境界

- `relay-agent/src/csr_signer.rs`
- `relay-agent/src/http_server.rs`
- `relay-agent/src/openssl_version.rs`
- `relay-agent/Cargo.toml`
- `relay-agent/Dockerfile`
- `world-server/lib/world/mtls_issuer.ex`
- `world-server/mix.exs`
- `world-server/Dockerfile`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
