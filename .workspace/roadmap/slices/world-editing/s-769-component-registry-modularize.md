---
id: s-769
slug: component-registry-modularize
status: planned
area: [shared-sim, protocol]
depends_on: [s-738]
---

# s-769 — コンポーネントレジストリのモジュール分割・宣言的登録と階層カテゴリパス

> 対応 Issue: [#769](https://github.com/FRICK-ELDY/alchemy/issues/769)

**届ける結果（体感 1 文）:** 1 コンポーネント = 1 モジュールと宣言的登録マクロへ整理され、既存挙動を一切変えずに Resonite 階層カテゴリとフィールド ID 規約の土台が揃う。

根拠: [resonite-component-foundation-plan.md](../../memo/resonite-component-foundation-plan.md)（W13）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `scene_store/registry.rs` の肥大化を解消し、`scene_store/components/`（`foo/mod.rs` 形式・非リーフ `mod.rs` は配線専用）へカテゴリ別分割。`NODE_FIELD_SPECS` は `components/node_fields.rs`、`lookup_field_spec` は `components/catalog.rs` へ移設 | 新規 `ComponentKind` の追加（[s-772](s-772-sphere-mesh-and-collider-benchmark.md)） |
| `components/catalog.rs` の宣言的マクロによる `ComponentKind` の `COUNT` / `index` / `from_u16` / `arena_summary_bit` / `lookup` / `ALL_COMPONENT_SPECS` の単一定義化 | Inspector ブラウザ UI の多階層表示（[s-771](s-771-inspector-hierarchical-component-browser.md)） |
| `ComponentSpec::category_path: &'static [&'static str]` の追加と既存 8 Kind への Resonite 準拠パス付与（既存 `ComponentCategory` は互換維持） | `ComponentRole` による投影抽象化（[s-770](s-770-component-role-abstraction.md)） |
| `protocol::edit_field_id` の新規フィールド番号帯規約（`1..=99` 凍結、新規フィールドは `k >= 1`・`k == 0` 拒否かつ閉区間 `local_idx = 0..=99` で `k * 100 + local_idx`）の文書化・`known_field_id` との整合・クレート責務分離テスト | 既存ワイヤ discriminant・既存 `edit_field_id` 値の変更 |

## 完了条件

- [ ] `client/shared-sim/src/scene_store/components/` 配下へ既存 8 Kind の `ComponentSpec` / `FieldSpec`、`components/node_fields.rs`（`NODE_FIELD_SPECS`）、`components/catalog.rs`（`lookup_field_spec` と登録マクロ）が分割され、非リーフ `mod.rs` は配線専用、`registry.rs` は re-export のみの薄い公開ファサードを維持する
- [ ] `components/catalog.rs` の単一宣言的マクロで `ComponentKind` の変換・テーブルが生成され、discriminant 重複・`COUNT` 不一致・`field_id` 衝突を検出する単体テストが通る
- [ ] 全登録 `ComponentSpec` が空でない `category_path` を持ち、既存 `category` との整合がテストで固定されている
- [ ] 番号帯検証の責務分担が実装・テストされている: `protocol` 側（`lib.rs` / `edit_field.rs`）で既存定数と `known_field_id` の凍結帯（`1..=99`）整合および番号帯ヘルパの境界（`k >= 1`・`k == 0` 拒否・`local_idx <= 99`）を検証し、`shared-sim` 側で各 `ComponentSpec` の全 `field_id` が所属 Kind の帯域または `1..=99` 凍結帯に収まり衝突しないことを検証する
- [ ] [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) と [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] 関連 `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/scene_store/registry.rs`、`client/shared-sim/src/scene_store/components/`、`protocol/src/lib.rs`、`protocol/src/edit_field.rs`、[07_protocol.md](../../../0_doc/architecture/current/07_protocol.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [第3波計画](../../memo/resonite-component-foundation-plan.md) · [s-738](s-738-slot-hierarchy-e2e-architecture.md) · [s-770](s-770-component-role-abstraction.md) · [s-771](s-771-inspector-hierarchical-component-browser.md)
