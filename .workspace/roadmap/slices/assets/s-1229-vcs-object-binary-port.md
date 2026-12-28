---
id: s-1229
slug: vcs-object-binary-port
status: planned
area: [assets, protocol]
depends_on: [x00c9]
---

# s-1229 — VCS オブジェクト検証の Port 受け渡しを直す

> 対応 Issue: [#1229](https://github.com/FRICK-ELDY/alchemy/issues/1229)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)

**届ける結果（体感 1 文）:** 上限の 1MiB までの VCS オブジェクトを問題なく push できる。

## 背景

- `Assets.VcsObject.verify/1` はオブジェクトを base64 と JSON に包んで Port に送る。
- Port の上限は 1,114,112 バイトなので、約 835KB を超えるオブジェクトは検証できない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 検証要求を生バイトで送り、1MiB までのオブジェクトを検証できる | オブジェクト形式の変更 |
| 上限超過と不正な入力は従来どおり拒否する | — |
| `encode_tree` と `encode_commit` は同じ Port で引き続き使える | — |

## 設計方針

- 要求の先頭に操作種別を示す 1 バイトを付ける。検証要求は続く部分を生バイトとして扱い、`encode_tree` と `encode_commit` は従来の JSON を載せる。

## 完了条件

- [ ] 1MiB ちょうどのオブジェクトを検証できるテストがある
- [ ] 上限を超える入力を拒否するテストがある
- [ ] `encode_tree` と `encode_commit` の既存テストが緑
- [ ] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` と `mix format` / `mix test` が緑

## 主変更境界

- `assets-server/lib/assets/vcs_object.ex`
- `assets-server/lib/assets/vcs_object/`
- `protocol/src/bin/vcs_object.rs`
- `protocol/src/vcs_object_port.rs`
- `assets-server/config/config.exs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
