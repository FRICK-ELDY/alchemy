---
id: s-728
slug: procedural-box-live-grab-host-sync
status: done
area: [host, client, shared-sim]
surface: [desktop, vr]
depends_on: [s-718]
---

# s-728 — プロシージャル Box の Live Grab／host Cuboid 昇格

> 対応 Issue: [#728](https://github.com/FRICK-ELDY/alchemy/issues/728)

**届ける結果（体感 1 文）:** Context 作成 → Attach 6 種で見える箱が、Desktop Live でも旧 Create Box と同様に掴める。

根拠: [resonite-like-procedural-box-plan.md](../../memo/resonite-like-procedural-box-plan.md)（W4.5）· s-715／s-718 後の Live 同期ずれ

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Create Empty → Attach（正道 6 種、最小は BoxCollider+Grabbable）後、同一 Live セッションで Desktop RMB Grab 可能 | Create Box マクロ置換（[s-719](s-719-create-box-macro.md)） |
| host_loop 結合（または同等）で `empty_nodes`→`CuboidBoxes` 昇格と `boxes.grabbable` を固定 | Rigidbody／摩擦／複合コライダ（[s-729](s-729-physics-component-ssot.md)） |
| クライアント `box_defs.grabbable` とホスト物理 Grab の契約をテストまたは architecture で固定 | Inspector Position／Epoch 行の Create 直後保証；Room Save 永続（S12） |

## 完了条件

- [x] Live 相当経路で Create→Attach 後に host `boxes.grabbable` が立つ自動テスト（host_loop 結合＋ sim 回帰）
- [x] Grab 契約は host `boxes.grabbable` 昇格で固定（Desktop RMB はマージ後スモーク；本 PR は client 変更なし）
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る

## 主変更境界

`host-server` `host_loop`／`sim`（`sync_procedural_box_projection`）、必要なら client Grab／投影の診断

← [分割計画](../../memo/resonite-like-procedural-box-plan.md) · [s-718](s-718-procedural-box-authoring-e2e.md) · [s-719](s-719-create-box-macro.md)
