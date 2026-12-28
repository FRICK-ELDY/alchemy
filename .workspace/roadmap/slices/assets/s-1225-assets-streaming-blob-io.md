---
id: s-1225
slug: assets-streaming-blob-io
status: planned
area: [assets, protocol]
---

# s-1225 — blob の入出力をストリーム処理にする

> 対応 Issue: [#1225](https://github.com/FRICK-ELDY/alchemy/issues/1225)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 大きなアセットを同時にアップロードしても、assets-server のメモリが膨らまない。

## 背景

- `assets-server/lib/assets_web/controllers/blob_controller.ex` は最大 100MB の本文をメモリに読み込む。
- `assets-server/lib/assets/blake3/worker.ex` は本文全体を Port に送る。
- 同時アップロード数の上限がない。
- ローカル保存のダウンロードはファイル全体を読み込む。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 受信を一時ファイルへストリームし、上限超過は途中で打ち切る | R2 への直接アップロード |
| ハッシュ計算は Port にパスを渡して行い、Port が読める場所を限定する | — |
| 同時アップロード数か合計バイト数に上限を設ける | — |
| ローカル配信は `send_file` で行い、認可とヘッダー方針を維持する | — |
| 失敗時に一時ファイルを残さない | — |
| CAS バックエンドと検疫ワーカーが、一時ファイルを参照して処理できる | 旧来の binary 契約だけを実装した外部検疫ワーカーのメモリ削減 |

## 設計方針

- `Assets.CAS.Backend` に、一時ファイルから保存する操作と、保存済み blob をファイルまたはストリームとして渡す操作を追加する。ローカルと S3 の両バックエンドが実装する。
- `Assets.Quarantine.Worker` に、ファイルを参照して検査する任意のコールバックを追加する。既定の `HeaderCheckWorker` と `NoopWorker` はこれに対応する。
- 旧来の `inspect_blob/3` だけを実装した外部検疫ワーカーには、従来どおり binary を渡す。検疫を省略しない。
- `Assets.Blobs.Fetch` は、ローカル保存の blob をファイルとして返せるようにする。

## 完了条件

- [ ] 既定の検疫ワーカーとローカル・S3 の両バックエンドで、アップロード時に本文全体をメモリに保持しない
- [ ] 旧来の `inspect_blob/3` だけを実装した検疫ワーカーでも検疫が実行されるテストがある
- [ ] 上限超過と同時数超過を拒否するテストがある
- [ ] 検疫・クォータ・重複排除の既存テストが緑
- [ ] ローカル配信が `send_file` になる
- [ ] [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)・[assets-server.md](../../../0_doc/architecture/assets-server.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` と `mix format` / `mix test` が緑

## 主変更境界

- `assets-server/lib/assets_web/controllers/blob_controller.ex`
- `assets-server/lib/assets/blobs/upload.ex`
- `assets-server/lib/assets/blobs/fetch.ex`
- `assets-server/lib/assets/blake3/`
- `assets-server/lib/assets/cas/backend.ex`
- `assets-server/lib/assets/cas/local.ex`
- `assets-server/lib/assets/cas/s3.ex`
- `assets-server/lib/assets/quarantine/`
- `protocol/src/bin/blake3_hash.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
