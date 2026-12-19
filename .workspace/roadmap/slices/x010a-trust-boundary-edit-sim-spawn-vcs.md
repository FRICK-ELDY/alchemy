---
id: x010a
slug: trust-boundary-edit-sim-spawn-vcs
status: done
---

# x010a — trust-boundary に edit / sim_state / SpawnTicket / VCS 行（P2-6）

> **ID:** `x010a` · **slug:** `trust-boundary-edit-sim-spawn-vcs` · **status:** `done` · **area:** `[docs]` · **depends_on:** `[x00b0, x00b2, x00b5, x00cc, x00d9, x0108]`  
> **優先度:** improvement-plan 2026-11-18 **P2-6**

目標: 横断正本 [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) に `…/edit`・`…/sim_state`・SpawnTicket・assets VCS push の行を現行防御どおり追記し、以降のスライス完了条件に「trust-boundary 該当行」を常設する。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P2-6 · [specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/specific-weaknesses-2026-11-18.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| trust-boundary の Zenoh / HTTP 表が edit・sim_state・SpawnTicket・VCS push の現状防御・非保証を載せる | peer-delivery 表の陳腐化修正；コード変更 |
| 新キー族・HTTP・IPC を変えるスライスは完了条件に trust-boundary 該当行を含める（roadmap 管理ルール） | PR テンプレの強制；既存 done スライスの遡及書き換え |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | trust-boundary 4 行 + 図 + 参照スライス | **done** |
| 2 | roadmap 管理ルール + improvement-plan 完了条件常設 + P2-6 closed | **done** |

## 完了条件

1. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) に `…/edit`・`…/sim_state`・SpawnTicket・VCS push 行がある。
2. roadmap README 管理ルールと improvement-plan「スライス完了条件」に trust-boundary 該当行が常設されている。
3. improvement-plan P2-6 が **完了（x010a）** 表記。

## やらない

- peer-delivery.md の edit「Spawn/Despawn のみ」修正（配送正本と脅威正本の分岐は**意図的に据え置き**；揃えるなら別スライス）
- PR テンプレ新設
- コード・テスト変更

← [目次](../README.md) · [x0109](x0109-overlay-rev-canonical-reset.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-11-18.md)
