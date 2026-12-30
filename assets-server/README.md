# assets-server

ローカル CAS（BLAKE3）または **S3 互換（Cloudflare R2）** + SQLite メタ + 固定 Quota（1GiB）。auth Bearer 必須。  
s3 時の GET は **短命署名 URL へ 302**（x001d）。BLAKE3 は常駐 `blake3-hash --serve` Port プール（x0075 / x008d；`PartitionSupervisor`。本数は起動時 `schedulers_online` / `BLAKE3_HASH_PARTITIONS`。Docker イメージに同梱。CI は `protocol` からビルド）。

## 起動

```bash
cd auth-server && docker compose up -d && cd ..
cd assets-server && docker compose up -d
# http://localhost:4004/health
# http://localhost:4004/ready
```

既定は `ASSETS_CAS_BACKEND=local`。R2: [manual/assets-cas-r2.md](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/0_doc/manual/assets-cas-r2.md) · [`.env.example`](https://github.com/FRICK-ELDY/alchemy/blob/main/assets-server/.env.example)

## 本番の Origin Cert 署名鍵

`docker-compose.prod.yml` では、Prefab の promote と VCS push で発行する Origin Cert の署名鍵を `.env.prod` で指定する。

| 設定 | 内容 |
|:---|:---|
| `ORIGIN_CERT_PRIVATE_KEY_PATH` | 必須。コンテナ内の `/data` 配下の絶対パス（例: `/data/origin_cert_private.pem`）。`/data` 以外に置くとコンテナの再作成で鍵が失われる。鍵は暗号化なしの PKCS#8 Ed25519 PEM（`openssl genpkey -algorithm ed25519`） |
| `ORIGIN_CERT_KID` | 任意。Cert に記録する鍵 ID（`[A-Za-z0-9._:-]` の 1〜64 文字。既定は `default`） |
| `ORIGIN_CERT_GENERATE_KEY` | 任意。`true` で鍵ファイルが無いときだけ起動時に生成する。既定は `false` |

初回は `ORIGIN_CERT_GENERATE_KEY=true` で一度起動して鍵を生成し、その後は設定を外す。鍵が未設定・不正な場合、assets-server は起動しない。鍵を失うと、それまでに発行した Cert を現在の鍵で検証できなくなるため、鍵ファイルはバックアップしておく。

## 例

```bash
bash ../.scripts/smoke-assets.sh
# R2（サーバー側を s3 にしたうえで・302 確認込み）:
# bash ../.scripts/smoke-assets-r2.sh
```

設計: [`.workspace/0_doc/architecture/assets-server.md`](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/0_doc/architecture/assets-server.md) · Slice [x001c](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/roadmap/slices/x001c-assets-cas-r2.md) · [x001d](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/roadmap/slices/x001d-assets-r2-presign.md)
