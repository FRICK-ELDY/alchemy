---
id: s-1048
slug: shader-dsl-parser-and-formatter
status: planned
area: [shared-sim, docs]
surface: [desktop, vr]
depends_on: [s-1047, s-911]
---

# s-1048 — Shader テキスト DSL パーサ・型検証・正規化フォーマッタと標準 lilToon テンプレート

> 対応 Issue: [#1048](https://github.com/FRICK-ELDY/alchemy/issues/1048)

**届ける結果（体感 1 文）:** Pure Rust の宣言的 Shader テキスト DSL（`param` / `tex` / `let` / `surface { ... }`）でシェーダーを読み書きでき、型検証と 100% 決定論的往復フォーマット（`parse(format(ast)) == Ok(ast)`）および標準 lilToon / PBS テンプレート展開が動作する。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 9）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/shared-sim/src/shader_ast/dsl/`（Pure Rust・`#![forbid(unsafe_code)]`・ゼロ外部パーサクレート）で宣言的 Shader DSL の字句解析・構文解析・静的型検証・正規化フォーマッタを実装する | `SceneStore` 子 Slot 群への双方向 Diff Apply とクライアントテキスト編集面 UI（[s-1051](s-1051-shader-dsl-scene-diff-apply.md)） |
| `parse_shader_dsl(&format_shader_dsl(&ast)) == Ok(ast)` の 100% 決定論的往復、入力サイズ上限・式ネスト深さ上限・構造化エラー（行・列・理由）による fail-closed 拒否を保証する | コメント・任意空白・任意レイアウトの保持（正規化フォーマット前提） |
| 標準 lilToon コアおよび標準 PBS をビルトイン Shader DSL テンプレート（`builtin_liltoon_dsl()` / `builtin_pbs_dsl()`）として提供し、そのままパース・型検証・IR 変換が通ることを保証する | WGSL コード生成・wgpu パイプライン構築（[s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md)） |

## 完了条件

- [ ] `client/shared-sim/src/shader_ast/dsl/` に lexer / parser / typecheck / formatter / builtin_templates が 500 行以下モジュール分割で実装されている
- [ ] `parse_shader_dsl(&format_shader_dsl(&graph)) == Ok(graph)` の往復テスト（算術・テクスチャサンプル・`ToonRamp` / `RimLight` / `MatCap` / `PbrLighting`・`param` / `tex` 宣言）が緑
- [ ] 標準 lilToon / PBS ビルトインテンプレートのパース→型検証→正規化フォーマット往復テストが緑
- [ ] 構文エラー・型不一致・未定義識別子・サイズ超過・ネスト超過・予算超過が構造化行/列エラーで fail-closed 拒否されるテストが緑
- [ ] `architecture/current/12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/shader_ast/dsl/`
- `client/shared-sim/src/shader_ast/mod.rs` · `client/shared-sim/src/lib.rs`
- [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1047](s-1047-shader-node-and-typed-ir.md) · [s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md) · [s-1051](s-1051-shader-dsl-scene-diff-apply.md)
