---
id: x011b
slug: overlay-empty-ceiling-recovery
status: done
---

# x011b — empty overlay × stride 天井でも回復経路があることの確認（P2-3）

> **ID:** `x011b` · **slug:** `overlay-empty-ceiling-recovery` · **status:** `done` · **area:** `[world, docs]` · **depends_on:** `[x0109, x00b7]`  
> **優先度:** improvement-plan 2026-12-02 **P2-3**

目標: empty overlay + empty patches の Save 短絡（x00b7）が stride 天井で rev を据え置く境界を否定系で固定し、**scene CAS / 非空 Save** で overlay rev → 0 → dormant が再び可能であることを確認する。挙動は変えない。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P2-3 · [x0109](x0109-overlay-rev-canonical-reset.md) · [x00b7](x00b7-overlay-canonical-save.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `session_overlay = {rev: 999_999, entries: []}` で empty Save は冪等（rev 不変・handover は依然 `:invalid_revision`） | 空 Save 短絡そのもので ceiling を解除する |
| 同状態から **scene CAS**（`append_scene_entry`）で overlay rev → 0、その後 dormant/handover 成功 | 管理 API による手動 overlay リセット |
| 同状態から **非空 Save**（既存 entity への `fields`/`parents` patch）でも overlay rev → 0 → handover 成功 | 本番経路での「空 entries のまま ceiling に達する」頻度の運用保証 |

### 契約（x0109 / x00b7 との関係）

- **空 Save 冪等**（x00b7）: entries 空かつ patches 空なら CAS しない → overlay rev 据え置き。天井でも同様。
- **天井回復**は scene CAS または非空 Save に寄せる（空 Save で canon を進めてまで reset しない）。x0109 の非保証を否定系で固定するだけ。

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 + improvement-plan 完了条件 | **done** |
| 1 | `session_overlay_test` 空 overlay×天井の否定系 | **done** |
| 2 | world-server.md / improvement-plan 完了化 | **done** |

## 完了条件

1. 空 overlay × ceiling の空 Save は rev 不変・handover `:invalid_revision`。
2. 同状態からの scene CAS で overlay rev → 0 → handover 成功。
3. 同状態からの非空 Save で overlay rev → 0 → handover 成功。
4. 本番コードの挙動変更なし（テスト・文書・slice のみ）。

---

← [目次](../README.md) · [x011a](x011a-input-dash-network-split.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
