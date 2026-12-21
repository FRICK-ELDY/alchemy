---
id: s-940
slug: formula-ring1-edit-acl
status: planned
area: [host, shared-sim, docs]
---

# s-940 — Formula / Dual-AST Ring 1 書込の編集 ACL 統合（評価 W1）

> 対応 Issue: [#940](https://github.com/FRICK-ELDY/alchemy/issues/940) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P0-1 / W1）

**届ける結果（体感 1 文）:** Formula / Dual-AST の Ring 1 書き込みが、人の編集と同じ保護ロック・サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定の門を通るようになり、共同編集者（co-editor）が Formula 経由で権限外の部品を書き換えられなくなる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `FormulaRoot` に最終書込アクター `sub`（または有効区画所有者）を保持し、`apply_logic_ring1_effect` で人の `EditProposal` と同一の ACL 検査（`SCENE_FLAG_LOCKED`・`EDIT_SCOPE_OWNER_SUB`・SoftLease・s-888 の `ContextRadialRoot` 本人限定）を評価する（または compile 時に同一区画・非ロック対象へ限定して fail-closed にする） | `world-server` での co-editor 本番付与 UI / role 配布（別スライス。本スライスはその前提条件） |
| ロック済み部品・他人区画・他人の `ContextRadialRoot` 配下へ Formula から書き込む否定系テストを `edit/acl/` に追加して CI 固定する | Formula の許可 ComponentKind / field 帯のスキーマ固定（将来提案） |
| `trust-boundary.md` の Logic 駆動 Ring 1 の保証・非保証記述を同一 PR で更新する | ライブ物理・Formula 計算のサーバ側正当性検証（Verifier 非保証） |

## 対象ファイル

- `client/shared-sim/src/dual_ast/kernel/formula_registry.rs`
- `client/host-server/src/live_edit/snapshot.rs`
- `client/host-server/src/host_loop/tick/dual_ast.rs`
- `client/host-server/src/edit/acl/subtree_lock.rs`
- `.workspace/0_doc/architecture/trust-boundary.md`

## 完了条件

- [ ] `apply_logic_ring1_effect`（および必要に応じ Formula compile 段階）で、保護ロック・サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定が fail-closed で適用される
- [ ] ロック済み部品・他人区画・他人の `ContextRadialRoot` への Formula 書込が拒否される否定系テストが追加され緑
- [ ] `.workspace/0_doc/architecture/trust-boundary.md` L18 の記述が現行仕様に合わせて更新される
- [ ] `cargo fmt --manifest-path client/Cargo.toml --check` / `cargo clippy --manifest-path client/Cargo.toml --workspace -- -D warnings` / `cargo test --manifest-path client/Cargo.toml --workspace` / `.scripts/check-pr-hygiene.sh` が緑
- [ ] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #940` を記載する
