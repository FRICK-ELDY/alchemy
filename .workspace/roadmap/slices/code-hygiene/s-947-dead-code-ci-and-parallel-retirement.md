---
id: s-947
slug: dead-code-ci-and-parallel-retirement
status: planned
area: [client, host, ci, docs]
---

# s-947 — `allow(dead_code)` の CI 可視化と並走系統の引退条件明文化（評価 W7・W8・W9）

> 対応 Issue: [#947](https://github.com/FRICK-ELDY/alchemy/issues/947) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P2-2 / W7・W8・W9）

**届ける結果（体感 1 文）:** `allow(dead_code)` の無秩序な増加が PR 衛生 CI で可視化・抑制され、Sheet sync / SimPatch や `system_ui` / UIX といった並走系統の引退条件と責務境界が明確になる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `.scripts/check-pr-hygiene.sh` に、変更ファイルで `allow(dead_code)` を新規追加する場合の直前行理由（分類: 未結線 / テスト専用 / 公開API ＋ スライス ID）検査と、`client/` 総数ログを追加する | 既存の `allow(dead_code)` 109 件すべてを本スライス単体でゼロにすること（段階削減の土台づくり） |
| 並走系統の引退条件・責務境界を明文化する: (1) Sheet sync → SimPatch 一本化の残範囲と引退条件、(2) `system_ui` → UIX（Phase B: `AdaptedLayout` 廃止）の移行順・引退条件、(3) XPBD（アバター拘束）と AVBD（剛体）の責務境界表（`current/12_shared_sim.md`） | `system_ui` や Sheet sync の大規模な削除実装そのもの（後続スライスへ分離） |

## 対象ファイル

- `.scripts/check-pr-hygiene.sh`
- `client/host-server/src/sim/epoch/mod.rs`
- `.workspace/0_doc/architecture/current/12_shared_sim.md`
- `.workspace/roadmap/slices/`（必要に応じ引退スライスまたは `retires:` 規約）

## 完了条件

- [ ] `.scripts/check-pr-hygiene.sh` が `allow(dead_code)` の新規追加時の理由チェックと総数ログを出力し、既存ブランチで緑
- [ ] Sheet sync → SimPatch、`system_ui` → UIX（Phase B）、XPBD / AVBD の責務境界と引退条件が文書化されている
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #947` を記載する
