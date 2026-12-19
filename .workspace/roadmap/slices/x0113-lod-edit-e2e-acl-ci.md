---
id: x0113
slug: lod-edit-e2e-acl-ci
status: done
---

# x0113 — lod / edit runtime E2E + ACL CI 配線（P1-2）

> **ID:** `x0113` · **slug:** `lod-edit-e2e-acl-ci` · **status:** `done` · **area:** `[e2e, client, docs]` · **depends_on:** `[x0108, x00c7, x00b2]`  
> **優先度:** improvement-plan P1-2（2026-12-02）

目標: WAN trust-probe が `frame/lod/*` の正系／否定系と `…/edit` の guest Proposal 到達／偽 Commit 破棄を検査し、`check-wan-acl-e2e-coverage.sh` に lod/edit `need_tag` を足して e2e workflow から直接呼ぶ。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P1-2 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md) · [x0108](x0108-new-wire-e2e.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| trust-probe WAN: host `frame_lod_key` put → guest 受信；guest lod put → peer 不達 | host-server の mid-band lod レート／内容の正しさ |
| trust-probe WAN: guest `EditProposal` AEAD が host CN subscriber に到達 | host-server が Proposal を accept／apply すること |
| trust-probe: guest 注入の偽 `EditCommit` が `…/edit` で peer に届き、open→decode→`host_pub`→`verify_edit_commit` で discard・tip 非更新（GUI `bus/edit.rs` と同順） | SharedState / snapshot gap / SoftLease UI；`alchemy-client-trust` への edit gate 抽出 |
| `.scripts/check-wan-acl-e2e-coverage.sh` が lod/edit `need_tag` を含み、`e2e-compose.yml` 両ジョブ＋WAN smoke 先頭から実行 | production `config.wan.json5` の自動同期；タグ文字列＝実行保証 |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | trust-probe lod/edit runtime | **done** |
| 2 | ACL `need_tag` + workflow / Makefile / smoke 配線 | **done** |

## 完了条件

1. CI で突合スクリプトが走らないと赤（workflow 直呼び＋smoke）。
2. lod/edit に `need_tag` がある。
3. trust-probe が lod 正系/否定系・guest EditProposal 到達・偽 EditCommit 破棄を閉じる。

← [目次](../README.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md) · [trust-boundary](../../0_doc/architecture/trust-boundary.md)
