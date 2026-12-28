---
id: s-1226
slug: assets-direct-object-upload
status: deferred
area: [assets, client]
depends_on: [s-1225]
---

# s-1226 — オブジェクトストレージへの直接アップロード

> 対応 Issue: [#1226](https://github.com/FRICK-ELDY/alchemy/issues/1226)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 大きなアセットのアップロードが assets-server を経由せず、ストレージへ直接届く。

## 背景

- S3 バックエンドでもアップロードは assets-server を経由する。
- R2 の presigned PUT は BLAKE3 を検証しないため、サーバー側の検証が必要である。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 一時領域へ presigned PUT で上げ、BLAKE3 と検疫を通過したものだけを確定する | 未検証オブジェクトの公開 |
| 確定する内容は、検証した内容と同一である。検証後に一時領域が書き換えられても確定内容は変わらない | 検証後の一時領域の再利用 |
| サイズ上限とクォータを事前に予約する | — |
| 期限切れの一時オブジェクトを掃除する | — |

## 完了条件

- [ ] 直接アップロードと確定の流れが動く
- [ ] ハッシュ不一致やサイズ超過のオブジェクトが確定されないテストがある
- [ ] 検証中や検証後に一時オブジェクトが書き換えられても、未検証の内容が確定されないテストがある
- [ ] 一時オブジェクトの掃除が動く
- [ ] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[assets-server.md](../../../0_doc/architecture/assets-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` と `mix format` / `mix test` が緑

## 主変更境界

- `assets-server/lib/assets/cas/s3.ex`
- `assets-server/lib/assets/blobs/`
- `client/app/src/api/`
- `client/app/src/inventory/blobs.rs`
- `client/vcs-store/src/remote.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
