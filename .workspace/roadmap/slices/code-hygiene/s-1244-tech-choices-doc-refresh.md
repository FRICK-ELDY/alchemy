---
id: s-1244
slug: tech-choices-doc-refresh
status: planned
area: [docs]
---

# s-1244 — 技術選定の文書を現在の構成に合わせる

> 対応 Issue: [#1244](https://github.com/FRICK-ELDY/alchemy/issues/1244)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md)

**届ける結果（体感 1 文）:** 技術選定の文書を読めば、今使っている技術とその理由が正しく分かる。

## 背景

- `.workspace/0_doc/tech-choices/` は Rapier を主物理、naga を直接依存として記載したままである。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 現在の依存と採用理由を反映する | 将来計画の追加 |
| 各技術の強みと、弱みをどう補っているかを書く | — |

## 完了条件

- [ ] `.workspace/0_doc/tech-choices/` の記載がマニフェストと一致する
- [ ] 古い記載が残っていない
- [ ] 文書内のリンク切れがない

## 主変更境界

- `.workspace/0_doc/tech-choices/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
