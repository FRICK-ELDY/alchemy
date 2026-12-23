---
id: s-1061
slug: code-editor-panel-ui-and-diagnostics
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-1057, s-912]
---

# s-1061 — Formula / Shader 共通コードエディタ UI 強化（スクロール・構文ハイライト・診断ジャンプ・独立パネル）

> 対応 Issue: [#1061](https://github.com/FRICK-ELDY/alchemy/issues/1061)

**届ける結果（体感 1 文）:** 8 行固定だったテキスト編集面がスクロール・キャレット選択・クリップボード貼付・構文ハイライト・エラー行ジャンプを備えた共通コードエディタパネルへ進化し、3D ノードグラフの隣に並べて快適にコード編集できる。

根拠: [protoflux-node-and-text-plan.md](../../memo/protoflux-node-and-text-plan.md)（Slice 6）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/code_editor/`（Pure Rust・`#![forbid(unsafe_code)]`・ゼロ外部クレート）に Formula DSL / Shader DSL 共通の複数行コードエディタ基盤（縦横スクロール・行番号ガター・キャレット移動・範囲選択・ローカル Undo/Redo・クリップボード貼付・`MAX_DSL_TEXT_BYTES` 上限保護）を実装する | 複数人による文字単位リアルタイム同時打鍵テキスト CRDT（ローカルバッファ編集 → Apply 時 AST Diff 適用で `SceneStore` CRDT へ統合する既存契約を維持） |
| 決定論的軽量トークナイザによる構文ハイライト（キーワード・型・関数／ノード名・数値・コメント・エラー行背景）と、構造化診断行（`L{line}:C{col}`）のクリックによる該当行・列への自動スクロール＆キャレットジャンプを実装し、定常フレームでの再トークナイズ・ヒープ確保を回避（ダーティ行／バージョンキャッシュ）する | LSP 外部プロセス連携・デバッガブレークポイント・マルチカーソル編集 |
| 既存の `spatial_lens/formula_text/` を新 `code_editor` へ載せ替えつつ、3D 空間ノードグラフの隣に並べて開ける独立コードエディタパネル表示モードに対応し、既存のリモート変更保護（`remote_changed_while_dirty`）と 2 フェーズ Apply（`s-912`）を維持する | `NodeCatalog` 連動の自動補完ポップアップとテンプレート挿入（[s-1062](s-1062-formula-dsl-flow-syntax-and-catalog-completion.md)） |

## 完了条件

- [ ] `client/app/src/code_editor/` のバッファ編集（改行・削除・キャレット移動・範囲選択・Undo/Redo・クリップボード貼付・UTF-8 境界安全・`MAX_DSL_TEXT_BYTES` 超過 fail-closed）単体テストが緑
- [ ] 縦横スクロール、トークナイザ構文ハイライト（Formula / Shader 切替対応）、診断クリックによる該当行・列ジャンプ、およびバッファ未変更フレームでのキャッシュ再利用（再構築スキップ）テストが緑
- [ ] `spatial_lens/formula_text/` が新 `code_editor` 経由で 8 行超の Formula DSL を編集・Apply・Revert でき、既存の `s-912` リモート変更保護・2 フェーズ Apply・`read_only` 拒否テストがすべて緑
- [ ] 独立パネル表示と Inspector 埋め込み表示の切替および Desktop / XR ポインタ・スクロール入力ルーティングテストが緑
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/code_editor/`（新規：`mod.rs`, `buffer.rs`, `highlight.rs`, `layout.rs`, `input.rs`, `tests.rs`）
- `client/app/src/spatial_lens/formula_text/{mod.rs,state.rs,ui.rs,commit.rs,tests.rs}`
- `client/app/src/spatial_lens/{binding.rs,controller/,extract/}`
- `client/app/src/surface/{desktop/,xr/}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/protoflux-node-and-text-plan.md) · [s-1057](s-1057-formula-flow-control-and-display-node.md) · [s-912](s-912-formula-dsl-scene-diff-apply.md) · [s-1062](s-1062-formula-dsl-flow-syntax-and-catalog-completion.md)
