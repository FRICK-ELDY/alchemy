---
id: s-1208
slug: wt-gateway-inprocess-crypto
status: planned
area: [wt-gateway]
surface: [web]
depends_on: [x0158]
retires: [wt-gateway/openssl-cli, wt-gateway/guest-pem-files]
---

# s-1208 — wt-gateway の暗号処理をプロセス内に移す

> 対応 Issue: [#1208](https://github.com/FRICK-ELDY/alchemy/issues/1208)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** Web Guest の入室が速くなり、Gateway のディスクに Guest の秘密鍵が残らない。

## 背景

- `wt-gateway/src/csr.rs` は CSR のたびに OpenSSL CLI で RSA-2048 鍵を作る。
- `wt-gateway/src/sha256_hex.rs` は SHA-256 の計算に `openssl dgst` を起動し、base64url も手書きしている。
- `wt-gateway/src/http_allocate.rs` が書く `guest-*.key.pem` を削除する処理がない。
- `sha2`・`base64`・`rcgen` は `wt-gateway/Cargo.lock` に推移的依存として既にある。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| SHA-256、base64url、CSR 生成をプロセス内で行う | relay-agent 側の証明書発行方式の変更 |
| Guest 鍵を `client/zenoh-connect` と同じ ECDSA P-256 にそろえる | 既存の OpenSSL 依存の Docker イメージ構成の維持 |
| 証明書と鍵は Zenoh の `*_base64` 設定でメモリから渡し、ディスクに書かない | — |
| 直接依存の追加は着手前に人承認を得る | — |

## 引退条件と目標レビュー期日

- **引退対象**: `wt-gateway/openssl-cli`、`wt-gateway/guest-pem-files`
- **引退条件**: プロセス内の CSR 生成とメモリ上の TLS 設定で、既存の allocate と Zenoh 接続のスモークが通ること。
- **目標レビュー期日**: **`2027-03-31`**（期日までに条件未達なら、本スライスに延期理由と新期日を記録する）

## 完了条件

- [ ] 着手前に `sha2`・`base64`・`rcgen` の直接依存化について人承認を記録する
- [ ] wt-gateway から OpenSSL CLI の呼び出しがなくなる
- [ ] Guest の秘密鍵がファイルに書かれない
- [ ] ECDSA P-256 の CSR で relay-agent の allocate と Zenoh mTLS 接続が成功する
- [ ] [08_relay.md](../../../0_doc/architecture/current/08_relay.md)・[wt-gateway.md](../../../0_doc/architecture/wt-gateway.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `wt-gateway/src/csr.rs`
- `wt-gateway/src/sha256_hex.rs`
- `wt-gateway/src/http_allocate.rs`
- `wt-gateway/src/zenoh_open.rs`
- `wt-gateway/Cargo.toml`
- `wt-gateway/Dockerfile`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
