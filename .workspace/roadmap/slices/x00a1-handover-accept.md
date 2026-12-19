---
id: x00a1
slug: handover-accept
status: done
---

# x00a1 — handover 候補 accept 二段階（P1-4）

> **ID:** `x00a1` · **slug:** `handover-accept` · **status:** `done` · **area:** `[world, client, docs]` · **depends_on:** `[x0080, x009e, x00a0]`  
> **優先度:** improvement-plan P1-4（MVCC Phase 1 必須ゲート）

目標: Presence 先頭への一発 lease 付与をやめ、**nominate（候補記録）→ accept（CAS で claimed `active_host_sub`・dormant）** の二段階にする。候補不在 / null は即 dormant。非 accept 候補に lease が付かない。**#308**: accept 時点では lease / Public `active` にせず、初回 host mutating で live 化。**#445**: nominate は旧 host の live/claim を維持（make-before-break；nominate 直後の host 空白を作らない）。

根拠: [improvement-plan-2026-11-12.md](../../0_doc/evaluation/improvement-plan-2026-11-12.md) P1-4 · x009e 非保証「candidate opt-in」 · [#445](https://github.com/FRICK-ELDY/alchemy/issues/445)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `POST …/handover` with `target_sub`: `handover_candidate_sub` を記録し、**現行の `active_host_sub` / `state` / lease は維持**（#445）。null → dormant + candidate クリア。pending 中の再 `handover(other)` は **candidate 差し替え**（cancel 必須ではない） | Presence / Server Operator の world 検証；旧 host プロセスの即停止 |
| `POST …/handover/accept`: caller == candidate のときだけ CAS で claimed host（`active_host_sub`・dormant・`host_lease_expires_at`=`host_claim_ttl_seconds`）+ overlay clear + candidate クリア。**前 host がまだ live でも cutover 可**（#445）。live+Public は初回 host mutating。claim TTL 超過は projection + sweeper で解放（#308） | 署名付き HostDelegation JWT；accept 前の dual-host 配信同期 |
| 否定系: nominate のみでは候補に host Token 不可；非 candidate の accept → 403；並行 accept は一方のみ成功；pending 中の takeover 横取り → 409（前 live host の renew/Token は可；claimed-dormant の promote/activate は candidate 解除まで拒否） | accept TTL の長寿命永続（短命カラムで十分） |
| GET / lease_view は期限切れ candidate を null 投影；sweeper が列を消す | — |

### 列

- `handover_candidate_sub`（nullable text）
- `handover_candidate_expires_at`（nullable utc；既定 ≈ host lease TTL）

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | migration + Rooms nominate/accept CAS | **done** |
| 2 | HTTP accept + session summary に candidate | **done** |
| 3 | client: leave nominate + Waiting accept | **done** |
| 4 | 否定系 + 保証表 | **done** |

## 完了条件

1. nominate 後は candidate をセットし、前 host が live/claimed ならそれを維持（#445；即 null/dormant にしない）。
2. 非 candidate accept → 403；accept 後のみ候補側の host Token 可。
3. client Leave は Presence 一発 lease をしない（nominate または dormant）。
