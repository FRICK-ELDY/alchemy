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

## 例

```bash
bash ../.scripts/smoke-assets.sh
# R2（サーバー側を s3 にしたうえで・302 確認込み）:
# bash ../.scripts/smoke-assets-r2.sh
```

設計: [`.workspace/0_doc/architecture/assets-server.md`](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/0_doc/architecture/assets-server.md) · Slice [x001c](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/roadmap/slices/x001c-assets-cas-r2.md) · [x001d](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/roadmap/slices/x001d-assets-r2-presign.md)
