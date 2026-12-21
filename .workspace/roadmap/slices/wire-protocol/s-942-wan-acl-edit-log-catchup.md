---
id: s-942
slug: wan-acl-edit-log-catchup
status: planned
area: [relay, host, client, ci, docs]
---

# s-942 — WAN zenohd ACL への `…/edit_log` 追加と増分 catchup 検証（評価 W3）

> 対応 Issue: [#942](https://github.com/FRICK-ELDY/alchemy/issues/942) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P1-1 / W3）

**届ける結果（体感 1 文）:** WAN 経由のクライアントでも EditCommit 欠落時に `…/edit_log` への増分 catchup が届くようになり、全量 snapshot へフォールバックせずに `op_chain_hash` 検証つきで素早く収束する。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `relay-server/config.wan.json5` と `config.wan.e2e.json5` に、`…/snapshot` と同型のルールで host の `declare_queryable` および guest の `get` に対する `…/edit_log` 許可を追加する | `default_permission: deny` の緩和や、未認証ロールへの許可拡大 |
| `.scripts/check-wan-acl-e2e-coverage.sh` に `edit_log` を追加し、WAN E2E で「欠落 → `edit_log` 増分応答 → snapshot を経ずに収束」を固定する | マルチテナント名前空間・CCU/帯域 QoS（目標・別スライス） |
| `.workspace/0_doc/architecture/trust-boundary.md` の `…/edit_log` 行の非保証（WAN での `edit_log` 欠落）を解消後の状態へ更新する | — |

## 対象ファイル

- `relay-server/config.wan.json5`
- `relay-server/config.wan.e2e.json5`
- `.scripts/check-wan-acl-e2e-coverage.sh`
- `.workspace/0_doc/architecture/trust-boundary.md`

## 完了条件

- [ ] `config.wan.json5` / `config.wan.e2e.json5` に `…/edit_log` の最小権限 ACL が追加されている
- [ ] `.scripts/check-wan-acl-e2e-coverage.sh` が `edit_log` を検査し、`e2e-compose`（`wan-host-e2e`）が緑
- [ ] `.workspace/0_doc/architecture/trust-boundary.md` の `…/edit_log` 行（L94）が更新されている
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #942` を記載する
