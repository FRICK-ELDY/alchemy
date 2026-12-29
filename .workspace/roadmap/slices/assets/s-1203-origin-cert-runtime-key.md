---
id: s-1203
slug: origin-cert-runtime-key
status: done
area: [assets]
depends_on: [x0065, x00ca]
---

# s-1203 — Origin Cert の署名鍵を本番で設定できるようにする

> 対応 Issue: [#1203](https://github.com/FRICK-ELDY/alchemy/issues/1203)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 本番の assets-server で Prefab の promote と VCS push が成功し、Origin Cert が発行される。

## 背景

- `:cert_signing_priv_key` と `:cert_signing_pub_key` を設定するのはテスト専用の `Assets.Vcs.Cert.install_test_key!/0` だけである。
- promote と push は `Cert.prepare_authorship_unless_present/2` を呼ぶため、鍵が未設定だと例外になる。
- `.workspace/0_doc/architecture/assets-server.md` でも鍵管理の本番化が未対応として挙がっている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `config/runtime.exs` から Ed25519 鍵と `kid` を読み込み、公開鍵は秘密鍵から導出する | 既存 Cert の再署名 |
| 本番で鍵が未設定または不正なら起動時に fail-closed で止める | 外部 KMS との連携 |
| 秘密鍵をログ・レスポンス・リポジトリに出さない | 複数 `kid` の並行検証 |

## 設計方針

- 既存の SpawnTicket 鍵と同じく、鍵ファイルのパスを環境変数で指定する。
- `SPAWN_TICKET_GENERATE_KEY` と同様に、開発用と e2e 用の compose では `ORIGIN_CERT_GENERATE_KEY=true` を明示して起動時に鍵を生成できるようにする。本番 compose ではこの自動生成を既定で無効にする。
- 鍵ファイルは暗号化なしの PKCS#8 Ed25519 PEM とし、設定名は `ORIGIN_CERT_PRIVATE_KEY_PATH`・`ORIGIN_CERT_KID`・`ORIGIN_CERT_GENERATE_KEY` とする。

## 完了条件

- [x] 環境変数から鍵を読み込む設定と、不正な鍵で起動を止めるテストがある
- [x] 開発用と e2e 用の compose で assets-server が起動できる
- [x] 本番 compose のスモークが緑で、`assets-server/.env.prod.example` に鍵の設定例がある
- [x] テスト専用関数を使わずに設定した鍵で Cert を発行・検証できる
- [x] 本番 compose と運用手順に必要な設定名を記載する
- [x] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[assets-server.md](../../../0_doc/architecture/assets-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [x] 関連する `mix format` / `mix credo --strict` / `mix test` が緑

## 主変更境界

- `assets-server/config/runtime.exs`
- `assets-server/lib/assets/vcs/cert.ex`
- `assets-server/lib/assets/vcs/cert/`
- `assets-server/docker-compose.prod.yml`
- `assets-server/.env.prod.example`
- `.scripts/smoke-prod-compose.sh`
- `assets-server/docker-compose.yml`
- `docker-compose.e2e.yml`
- `docker-compose.dev.federation.yml`
- `docker-compose.dev.web-guest-room.yml`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
