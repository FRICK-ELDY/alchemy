---
id: x0109
slug: overlay-rev-canonical-reset
status: done
---

# x0109 — overlay revision を canonical 更新時に 0 へ（P2-2）

> **ID:** `x0109` · **slug:** `overlay-rev-canonical-reset` · **status:** `done` · **area:** `[world, docs]` · **depends_on:** `[x009e, x00b7]`  
> **優先度:** improvement-plan 2026-11-18 **P2-2**

目標: canonical を進める save / scene CAS で `session_overlay.revision` を **0** に戻し、stride 上限到達後も部屋が復旧できるようにする。packed GenRev の単調性は維持する。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P2-2 · [opus-specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/opus/opus-specific-weaknesses-2026-11-18.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `POST …/scene/save` 成功後、overlay は empty（rev **0** + entries `[]`） | host 交代 clear の bump 廃止 |
| `POST/DELETE …/scene/entries` 成功後、overlay **revision → 0**（**entries は保持**） | overlay-only mutate の reset |
| packed = `pack(c+1, 0)` は旧 `pack(c, o)` より大きい（`o < 1e6`） | 既存汚染行（overflow ledger）の自動修復 |
| overlay≈`999_999` のあと **非空** save / scene CAS で rev 0 → dormant / takeover が再び可能 | 管理 API による手動 overlay リセット；**空 overlay の空 Save**（x00b7 冪等短絡）での ceiling 復旧 |

### 契約（x009e との関係）

- **host clear**（dormant / takeover / lease expire / accept cutover；#445 nominate は対象外）: 従来どおり entries 破棄 + **overlay rev bump**（canonical 不変のため）
- **canonical advance**（save / scene CAS）: overlay rev → **0**（save は entries も空；scene CAS は `json_set` で rev のみ）
- **空 Save 冪等**（x00b7）: entries 空かつ patches 空なら CAS しない → overlay rev も据え置き。ceiling 復旧は scene CAS か非空 Save に寄せる（空 Save で canon を進めてまで reset しない）

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `cas_set_scene` / `cas_set_scene_and_cleared_overlay` + 境界テスト | **done** |
| 2 | world-server / x009e / x00b7 / improvement-plan | **done** |

## 完了条件

1. Save / scene CAS 後の composed overlay 成分が `0`。
2. packed が旧値より大きい（後退なし）。
3. overlay stride ceiling 直後の **save** と **scene CAS** の双方で dormant/takeover が成功する否定系。
4. host-clear bump / stride fail-closed は維持。
5. 空 overlay × ceiling の空 Save は冪等のまま（rev 不変）と明記。
