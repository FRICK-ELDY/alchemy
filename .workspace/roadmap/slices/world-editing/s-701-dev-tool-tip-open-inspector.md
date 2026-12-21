---
id: s-701
slug: dev-tool-tip-open-inspector
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-926]
---

# s-701 — Dev Tool ツールチップ MVP（先端選択 → Open Inspector）

> 対応 Issue: [#701](https://github.com/FRICK-ELDY/alchemy/issues/701)

**届ける結果（体感 1 文）:** 黄色いコーン（`ConeMesh` + `ConeCollider`）の見た目を備えた Resonite 風の Dev ツールを装備し、先端で対象を選んで Inspector を開ける。

根拠: [desktop-vr-controls-slice-plan.md](../../memo/desktop-vr-controls-slice-plan.md) · [s-926](s-926-cone-mesh-and-collider.md) · [Resonite Dev Tool](https://wiki.resonite.com/Dev_Tool)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| [s-926](s-926-cone-mesh-and-collider.md) の **`ConeMesh`（黄色 `Material`）+ `ConeCollider`** で構成された、装備可能な **Dev Tool**（先端ヒットで対象を選択できる） | Resonite 全機能（Create New・Destroy Selected・Gizmo Options 一式・Origin Sniping 高度技） |
| 選択中オブジェクト（無選択時は Root 相当）へ **Open Inspector**（既存 Spatial Lens） | ProtoFlux / 実行可能ツール、ユーザー任意コード |
| Desktop または XR のどちらか一方以上で「装備 → 選択 → Inspector」が再現できる | 両 surface の完全パリティを同一 PR で必須化 |
| クローン実装ではなく Alchemy の Lens / Context / `SceneStore` コンポーネント契約に載せる | 新規依存クレートの無断追加 |

## 完了条件

- [ ] 前提 [s-926](s-926-cone-mesh-and-collider.md) の `ConeMesh` + `ConeCollider` と黄色 `Material` を用いて Dev Tool の見た目・当たり判定が構築されている
- [ ] Dev Tool 装備と先端選択の状態機械がテストまたは再現手順で固定されている
- [ ] Open Inspector が既存 Spatial Lens を開く
- [ ] [feel_edit_experience.md](../../feel_edit_experience.md) または client 保証表に MVP 範囲を追記した
- [ ] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

← [分割計画](../../memo/desktop-vr-controls-slice-plan.md) · [s-926](s-926-cone-mesh-and-collider.md) · [Resonite Dev Tool](https://wiki.resonite.com/Dev_Tool)
