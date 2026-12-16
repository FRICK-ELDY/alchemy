---
id: s-738
slug: slot-hierarchy-e2e-architecture
status: planned
area: [client, shared-sim, host]
surface: [desktop, vr]
depends_on: [s-737]
---

# s-738 — 資産 Slot 階層 E2E と architecture 保証表更新

> 対応 Issue: [#738](https://github.com/FRICK-ELDY/alchemy/issues/738)

**届ける結果（体感 1 文）:** 階層マクロ経路の手順と保証表が正本になり、資産 Slot 分離が「できること」として文書化される。

根拠: [resonite-like-slot-hierarchy-plan.md](../../memo/resonite-like-slot-hierarchy-plan.md)（W12）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §9

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Feel／手順書が §5.1 階層（手作業または +B）で見える・掴めるを再現 | Room Save／再シード永続（S12） |
| 結合または SceneStore 操作テストで階層経路を固定（セッション内 Late Join まで） | Web Guest パリティ |
| `architecture/current`（少なくとも `10_client_app` / `12_shared_sim`）から「資産 Slot 分離」非保証を外し、明示 Ref／ObjectRoot Grab を反映 | BakeMesh、複数 Material、SpawnPrefab 原子化 |

## 完了条件

- [ ] Feel 本線または同等手順が第2波階層を指す
- [ ] 階層経路の自動テスト（Late Join 投影まで）が緑
- [ ] architecture 保証表がコードと同じ PR で更新されている
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

手順・テスト文書、`.workspace/0_doc/architecture/current/10_client_app.md`、`12_shared_sim.md`（必要なら host）

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-737](s-737-procedural-box-legacy-path-removal.md) · [s-718](s-718-procedural-box-authoring-e2e.md)
