---
id: s-733
slug: cross-entity-component-ref
status: planned
area: [shared-sim, client, host]
surface: [desktop, vr]
depends_on: [s-715]
---

# s-733 — クロス Entity ComponentRef 解決（資産 Slot 描画）

> 対応 Issue: [#733](https://github.com/FRICK-ELDY/alchemy/issues/733)

**届ける結果（体感 1 文）:** 子 Slot の BoxMesh／Material を親側 MeshRenderer が明示参照し、描画できる。

根拠: [resonite-like-slot-hierarchy-plan.md](../../memo/resonite-like-slot-hierarchy-plan.md)（W7）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5.2

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 明示 `ComponentRef` が attached・enabled・正しい Kind なら **owner が異なっても** 解決 | `0` 暗黙解決の意味変更（[s-734](s-734-explicit-mesh-renderer-refs.md)） |
| MeshRenderer 描画 half-extent が他 Entity の BoxMesh Size を読める | BakeMesh、複数 Material、権限バイパス |
| SoftLease／検疫／署名を弱めない | SpawnPrefab 原子化 |

## 完了条件

- [ ] `resolve_*`（または後継 API）がクロス Entity 明示 Ref を解決する単体テスト
- [ ] 明示 Ref の欠落・disabled・wrong kind・detached は fail-closed（未解決＝非描画）
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る
- [ ] 本スライス PR では `architecture/current` を更新しない（確定は [s-738](s-738-slot-hierarchy-e2e-architecture.md)）

## 主変更境界

`client/shared-sim/src/scene_store/projection.rs`（必要なら呼び出し側 `client/app` scene 投影）

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-715](s-715-procedural-box-runtime-projection.md) · [s-734](s-734-explicit-mesh-renderer-refs.md)
