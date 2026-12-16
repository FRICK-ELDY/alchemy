---
id: s-737
slug: procedural-box-legacy-path-removal
status: in_progress
area: [shared-sim, client, host]
surface: [desktop, vr]
depends_on: [s-736]
---

# s-737 — プロシージャル Box 旧経路分解（Material-only / HALF_EXTENT 正本排除）

> 対応 Issue: [#737](https://github.com/FRICK-ELDY/alchemy/issues/737)

**届ける結果（体感 1 文）:** 新規 Box の見た目・掴みがコンポーネント投影だけを正本とし、旧 shortcut フォールバックに依存しない。

根拠: [resonite-like-slot-hierarchy-plan.md](../../memo/resonite-like-slot-hierarchy-plan.md)（W11）· [resonite-like-procedural-box-design.md](../../memo/resonite-like-procedural-box-design.md) §5.4 · [s-729](s-729-physics-component-ssot.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Material-only `HALF_EXTENT` 描画フォールバックを削除（定数／テストで固定） | 全旧シードの自動アップグレード／移行ウィザード |
| 新規作成経路でノード `HALF_EXTENT`／FLAGS を形状・Grab 正本にしない | Sphere 等他プリミティブの同水準分解（別スライス） |
| [s-729](s-729-physics-component-ssot.md) と矛盾しない SSoT 境界 | Rigidbody フルパリティ |

## 完了条件

- [x] `entity_material_only_fallback_half_extent`（または同等）経路が削除／常時 `None` でテスト固定
- [x] 新 +B／階層経路がフォールバック無しで描画・Grab するテスト
- [x] 関連 `cargo fmt` / `clippy -D warnings` / 単体テストが通る
- [x] architecture への反映は [s-738](s-738-slot-hierarchy-e2e-architecture.md) と同一または先行 PR で整合

## 主変更境界

`client/shared-sim/src/scene_store/projection.rs`、`client/app/src/scene/`、必要なら host／Manifest シード境界の明示

← [第2波計画](../../memo/resonite-like-slot-hierarchy-plan.md) · [s-736](s-736-create-box-slot-hierarchy-macro.md) · [s-729](s-729-physics-component-ssot.md)
