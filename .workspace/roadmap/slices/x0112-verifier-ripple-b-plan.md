---
id: x0112
slug: verifier-ripple-b-plan
status: done
---

# x0112 — Verifier を波及検証（B 案）へ（P1-1）

> **ID:** `x0112` · **slug:** `verifier-ripple-b-plan` · **status:** `done` · **area:** `[world, docs]` · **depends_on:** `[x00e5]`  
> **優先度:** improvement-plan P1-1（2026-12-02）

目標: Spot-Check / ライブ正当性を約束する overview・`AuditEngine.spot_check/4` をやめ、B 案（ライブは host 信頼・波及は world 検証・client 自衛）で overview / Verifier / trust-boundary を一致させる。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P1-1 · [host-verifier-abandon-redesign.md](../memo/host-verifier-abandon-redesign.md) · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `World.Verifier.verify_ripple/3` → `:world, :ripple_engine`（既定 `NoopRippleEngine`）の注入面 | ライブ Frame / XPBD の物理的正しさ（Frame Spot-Check は追わない） |
| overview・trust-boundary 三層・world-server 保証表が「ライブ正当性を保証しない」で一致 | Save 等 HTTP 門番への `verify_ripple` 本配線（既存 schema/ManifestSeal が正本；フックは予約） |
| `op_chain_hash` の文書上の役割が「永続化整合 + 通報証拠」 | Proprietary 閾値・統計ヒューリスティックの OSS 実装 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `RippleEngine` / `verify_ripple/3` + Noop + テスト | **done** |
| 2 | overview / trust-boundary / world-server / scene_store / LICENSE 系 | **done** |

## 完了条件

1. overview と `World.Verifier` の保証文が「ライブ正当性を保証しない」で一致する。
2. `spot_check/4` / `AuditEngine` 名が実行コードから消えている。
3. trust-boundary に B 案の三層表がある。

← [目次](../README.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md) · [trust-boundary](../../0_doc/architecture/trust-boundary.md)
