---
id: s-946
slug: architecture-tables-and-wt-gateway-doc
status: planned
area: [docs]
---

# s-946 — `architecture/` 保証表の簡潔化・古い記述修正と `wt-gateway.md` 新設（評価 W10）

> 対応 Issue: [#946](https://github.com/FRICK-ELDY/alchemy/issues/946) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P2-1 / W10）

**届ける結果（体感 1 文）:** `.workspace/0_doc/architecture/` の保証表が「現行の保証 / 非保証」をひと目で読める正本に戻り、`wt-gateway` の保証境界も独立文書として参照できるようになる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `trust-boundary.md`（特に L54 の Web Guest 節）や `client.md` の保証表セルからスライス ID の経緯羅列を末尾の「参照スライス」表へ分離し、各セルを現行の保証 / 非保証のみに簡潔化する | 実装コードやワイヤ仕様の変更（ドキュメント整理のみ） |
| `client.md` の古い記述（剛体ソルバー XPBD → AVBD 既定、Frame encode protobuf → FlatBuffers。30Hz は s-941 で扱う）と `overview.md` のワイヤー可視化・Web Guest 経路を現行コードへ同期する | 過去の評価アーカイブや完了済みスライス本文の書き換え |
| `wt-gateway/src/lib.rs` の保証・非保証をもとに `.workspace/0_doc/architecture/wt-gateway.md` を新設し、`overview.md` / `current/README.md` からリンクする | — |

## 対象ファイル

- `.workspace/0_doc/architecture/trust-boundary.md`
- `.workspace/0_doc/architecture/client.md`
- `.workspace/0_doc/architecture/overview.md`
- `.workspace/0_doc/architecture/current/README.md`
- `.workspace/0_doc/architecture/wt-gateway.md`（新設）

## 完了条件

- [ ] `trust-boundary.md`・`client.md` の保証表セルが現行の保証 / 非保証に簡潔化され、スライス経緯が末尾参照表へ分離されている
- [ ] `client.md` の XPBD / protobuf 記述および `overview.md` のワイヤー可視化・Web Guest 経路が現行実装と一致している
- [ ] `.workspace/0_doc/architecture/wt-gateway.md` が新設され、リンク切れがない
- [ ] `.scripts/check-pr-hygiene.sh` が緑である
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #946` を記載する
