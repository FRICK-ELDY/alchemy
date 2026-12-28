---
id: s-1204
slug: vcs-store-blob-input-validation
status: planned
area: [client]
depends_on: [x00cd, s-1105]
---

# s-1204 — vcs-store のハッシュ検証と送信対象の検証を強化する

> 対応 Issue: [#1204](https://github.com/FRICK-ELDY/alchemy/issues/1204)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** VCS の push では、自分が送ろうとした内容だけが、正しいハッシュのまま送信される。

## 背景

- `client/vcs-store/src/store/local.rs` の `cas_parts` は長さだけを確認しており、`normalize_commit_hash` と同じ 16 進数の検証をしていない。
- `client/vcs-store/src/store/push.rs` は negotiate 応答の値をそのまま読み出し、アップロード後にハッシュを照合している。
- CAS への書き込みは `fs::write` を直接使っている。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| CAS のパスに使う値は 64 桁の 16 進数だけを受け付ける | リモートサーバーの可用性 |
| negotiate 応答のうち、要求した集合に含まれない値は拒否する | push のワイヤ形式の変更 |
| アップロード前に blob と VCS オブジェクトの内容の BLAKE3 を照合する | ローカルディスクの暗号化 |
| CAS の書き込みは一時ファイルからの rename で原子的に行う | — |

## 完了条件

- [ ] 16 進数以外の値を `cas_parts` が拒否するテストがある
- [ ] 要求していないハッシュを含む negotiate 応答で、何もアップロードせずに失敗するテストがある
- [ ] 内容が壊れたローカル blob と VCS オブジェクトをアップロードしないテストがある
- [ ] CAS 書き込みが原子的になる
- [ ] [client.md](../../../0_doc/architecture/client.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/vcs-store/src/store/local.rs`
- `client/vcs-store/src/store/push.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
