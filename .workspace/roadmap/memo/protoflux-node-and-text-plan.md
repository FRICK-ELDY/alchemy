# Alchemy メモ — ProtoFlux スタイル共通ノードツール・ノードブラウザ・テキストプログラミング強化 設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/world-editing/s-*`](../slices/world-editing/)）
* **日付**: 2026-12-23
* **親本線**: [`../../0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md) · [`../feel_edit_experience.md`](../feel_edit_experience.md) · [`dual-ast-kernel-plan.md`](dual-ast-kernel-plan.md) · [`shader-dual-ast-and-liltoon-plan.md`](shader-dual-ast-and-liltoon-plan.md)
* **後続計画**: [ProtoFlux 公開コアの分析に基づく Formula の表現力と共同編集の強化](protoflux-formula-evolution-plan.md)（2026-12-29）。以下の現状記述は本書策定時点のもの。

---

## 1. 背景と目的

現行コードベースには、`FormulaRoot` / `FormulaNode` の Dual-AST 基盤（[`s-909`](../slices/world-editing/s-909-formula-components-and-typed-ir.md)〜[`s-914`](../slices/world-editing/s-914-formula-spatial-node-wiring-and-pack-unpack.md)）、Zero-SubSlot 3D インスタンシング空間ノードエディタ（`client/app/src/dual_editor/`）、および Common Tools 基盤（[`s-933`](../slices/world-editing/s-933-common-tools-core-and-dev-tool-migration.md)〜[`s-936`](../slices/world-editing/s-936-common-tools-xr-hand-equip-and-marker.md)、現状は `DevTool` のみ）が着地している。また、シェーダーの Dual-AST 編集基盤（[`s-1040`](../slices/world-editing/s-1040-material-renderer-ref-sync.md)〜[`s-1053`](../slices/world-editing/s-1053-unity-liltoon-import-mapper.md)）も計画済みである。

一方で、Resonite の ProtoFlux / ProtoFlux Tool / ノードブラウザ（`Category:ProtoFlux`）のように**「専用ツールを装備し、カテゴリ階層パネルからノードを取り出して空間に配置し、直感的に結線・観察・テキスト編集を往復する体験」**に向けて、以下のギャップが残っている。

1. **共通ノードカタログと Formula ノード種別の不足**: 現行 `FormulaOp` は 33 種（基本四則・比較・基本トリガー・入出力）に留まり、三角関数・ベクトル演算・時間（`ElapsedTime`/`DeltaTime`）・Flow 制御（`If`/`Sequence`/`Delay`）・値観察（`Display`）が欠けている。また Formula と Shader を横断してカテゴリ階層・ポート仕様・検索キー・DSL シンボルを一元提供する静的カタログが存在しない。
2. **専用 Node Tool（ProtoFlux Tool 相当）の不在**: `CommonToolKind` が `DevTool` のみであり、ノード編集に特化したツール装備・Context Radial（ブラウザ起動・Pack/Unpack・Packing Root 指定・削除）・ワイヤー切断・Input/Display 引き出し・参照グラブからのノード自動生成がない。
3. **ノード専用パネル（Node Browser）の不在**: カテゴリ階層ツリーと検索からノードを選び、空間の任意座標へ取り出して（スポーンして）そのまま結線できる専用パネルが存在しない。
4. **テキストプログラミング面の制約**: 現行 `client/app/src/spatial_lens/formula_text/` は Inspector 右ペイン埋め込み・最大 8 行固定・スクロール／キャレット選択／構文ハイライト／診断行ジャンプ／補完なしであり、本格的なコード編集体験に不足している。

---

## 2. 設計原則（確定方針）

### 2.1 Formula / Shader 共通基盤（Formula 先行実装 → Shader 統合）

- **単一カタログ SSoT（`NodeCatalog`）**: `client/shared-sim/src/node_catalog/`（Pure Rust・`#![forbid(unsafe_code)]`・ゼロ外部クレート）に `NodeDomain::Formula | NodeDomain::Shader` の静的ノード仕様（階層カテゴリパス・ポート型・検索エイリアス・DSL シンボル・既定ペイロード）を定義し、Node Browser・FluxTool スポーン・コードエディタ補完・3D ノード描画をすべて同じ仕様から駆動する。
- **1 ノード = 1 子 Slot × Zero-SubSlot 3D 描画の維持**: Node Browser から空間へ取り出したノードも `FormulaRoot` / `ShaderRoot` 配下の子 Slot として `EditSpawnPrefab` で生成し、Packed 時の 0 ドローコール／0 物理コストおよび複数人同時編集（Property-level LWW・SoftLease・個人別 Undo）をそのまま維持する。
- **Flow 制御の入力参照方式維持**: `FormulaNode` の「下流入力側が上流を参照する」設計を壊さず、`FORMULA_NODE_IMPULSE_IN_SLOT = 3214`（`0=Primary/True, 1=Alt/False`）を追加して `If` / `Sequence` の分岐・順次発火を表現する。`Delay` は固定上限タイマーキューで定常 tick ゼロアロケーションと Host Handover スナップショットを保証する。
- **権限・サンドボックス境界の維持**: すべてのシーン変更は既存 `EDIT_SCENE`（共有パネル操作は `OPERATE_INSPECTOR`）＋署名付き `EditProposal` 経路を通し、認証・認可・fail-closed 検証を一切緩和しない。新規外部クレート追加も行わない。

### 2.2 コンポーネント Discriminant・`edit_field_id` 割り当て

`protocol/src/edit_field_ids.rs` の `k * 100 ..= k * 100 + 99` 規約に従い、Shader 計画（`s-1040`〜`s-1053`）が予約済みの `36..=39`（`ShaderRoot=36`, `ShaderNode=37`, `Texture2D=38`, `LilToonMaterial=39`）と衝突しない **`40..=41`** および既存 `FormulaNode` 帯域 `3200..=3299` を割り当てる。

| `ComponentKind` | Discriminant | `ComponentRole` | 帯域 / 追加フィールド | 主な用途 | 導入スライス |
|:---|---:|:---|:---|:---|:---|
| `FormulaNode`（拡張） | `32` | `ComponentRole::Logic`（`7`） | `3200..=3299` 内追加: `FORMULA_NODE_IMPULSE_IN_SLOT = 3214` | `If` / `Sequence` の上流 Impulse 出力スロット選択（`0=Primary/True, 1=Alt/False`） | [s-1057](../slices/world-editing/s-1057-formula-flow-control-and-display-node.md) |
| `FluxTool`（新規） | `40` | `ComponentRole::Marker`（`8`） | `4000..=4099` 予約（マーカー専用・フィールドなし、`DevTool = 35` と同型） | ProtoFlux Tool 相当の Common Tool 識別マーカー | [s-1058](../slices/world-editing/s-1058-flux-common-tool-and-context-radial.md) |
| `NodeBrowser`（新規） | `41` | `ComponentRole::Ui`（`9`） | `4100..=4199`（`NODE_BROWSER_DOMAIN = 4100`, `NODE_BROWSER_CATEGORY_HASH = 4101`） | Grabbable 共有ノード専用パネル（`SceneInspector = 29` と同型） | [s-1059](../slices/world-editing/s-1059-node-browser-panel-and-spatial-spawn.md) |

---

## 3. 依存関係とスライス一覧（1 PR = 1 スライス、計 8 スライス）

```mermaid
flowchart TB
  S1["s-1056 #1056<br/>Slice 1: 共通 NodeCatalog ＆ Formula Math/Vector/Time ノード拡充"]
  S2["s-1057 #1057<br/>Slice 2: Formula Flow 制御 (If/Sequence/Delay) ＆ Display ノード"]
  S3["s-1058 #1058<br/>Slice 3: Node Tool (FluxTool) 装備・Prefab・Context Radial"]
  S4["s-1059 #1059<br/>Slice 4: ノード専用パネル (NodeBrowser) ＆ 空間スポーン"]
  S5["s-1060 #1060<br/>Slice 5: FluxTool 空間操作 (切断・Input/Display 引き出し・参照ノード化)"]
  S6["s-1061 #1061<br/>Slice 6: 共通コードエディタ UI (スクロール・ハイライト・診断ジャンプ)"]
  S7["s-1062 #1062<br/>Slice 7: Formula DSL Flow/Display 構文拡充 ＆ Catalog 連動補完"]
  S8["s-1063 #1063<br/>Slice 8: ShaderNode の NodeCatalog / Browser / Tool / エディタ統合"]

  S1 --> S2
  S1 --> S4
  S2 --> S5
  S3 --> S4 --> S5
  S2 --> S6 --> S7
  S2 --> S7
  S1 --> S7
  S5 --> S8
  S7 --> S8
```

| 順 | Phase | スライス | Issue | 目的 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | Phase 1: ノード種別・実行機能・カタログ | [s-1056](../slices/world-editing/s-1056-node-catalog-and-formula-math-time-ops.md) | [#1056](https://github.com/FRICK-ELDY/alchemy/issues/1056) | 共通 `NodeCatalog` 基盤と Formula 数学・ベクトル・時間ノード拡充 | s-910, s-911 |
| 2 | Phase 1: ノード種別・実行機能・カタログ | [s-1057](../slices/world-editing/s-1057-formula-flow-control-and-display-node.md) | [#1057](https://github.com/FRICK-ELDY/alchemy/issues/1057) | Formula Flow 制御ノード（`If` / `Sequence` / `Delay`）と `Display`（値観察）ノード | s-1056, s-913 |
| 3 | Phase 2: FluxTool ＆ NodeBrowser | [s-1058](../slices/world-editing/s-1058-flux-common-tool-and-context-radial.md) | [#1058](https://github.com/FRICK-ELDY/alchemy/issues/1058) | `FluxTool` の Common Tools 追加・装備・Context Radial 統合 | s-914, s-936 |
| 4 | Phase 2: FluxTool ＆ NodeBrowser | [s-1059](../slices/world-editing/s-1059-node-browser-panel-and-spatial-spawn.md) | [#1059](https://github.com/FRICK-ELDY/alchemy/issues/1059) | ノード専用パネル（`NodeBrowser`）とカテゴリ選択からの空間ノードスポーン | s-1056, s-1058, s-887 |
| 5 | Phase 2: FluxTool ＆ NodeBrowser | [s-1060](../slices/world-editing/s-1060-flux-tool-wire-cut-pull-and-ref-spawn.md) | [#1060](https://github.com/FRICK-ELDY/alchemy/issues/1060) | `FluxTool` 空間操作強化（ワイヤー切断・Input/Display 引き出し・参照からノード生成） | s-1057, s-1059, s-905 |
| 6 | Phase 3: テキストプログラミング強化 | [s-1061](../slices/world-editing/s-1061-code-editor-panel-ui-and-diagnostics.md) | [#1061](https://github.com/FRICK-ELDY/alchemy/issues/1061) | Formula / Shader 共通コードエディタ UI 強化（スクロール・ハイライト・診断ジャンプ・独立パネル） | s-1057, s-912 |
| 7 | Phase 3: テキストプログラミング強化 | [s-1062](../slices/world-editing/s-1062-formula-dsl-flow-syntax-and-catalog-completion.md) | [#1062](https://github.com/FRICK-ELDY/alchemy/issues/1062) | Formula DSL の Flow / Display 構文拡充と `NodeCatalog` 連動補完・テンプレート挿入 | s-1056, s-1057, s-1061 |
| 8 | Phase 4: Shader Dual-AST 統合 | [s-1063](../slices/world-editing/s-1063-shader-node-catalog-browser-and-tool-integration.md) | [#1063](https://github.com/FRICK-ELDY/alchemy/issues/1063) | `ShaderNode` の共通 `NodeCatalog`・`NodeBrowser`・`FluxTool`・コードエディタ統合 | s-1060, s-1062, s-1047, s-1051, s-1052 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。
