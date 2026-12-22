---
id: s-959
slug: hygiene-dead-code-parser
status: done
area: [ci]
depends_on: [s-947]
---

# s-959 — `check-pr-hygiene.sh` の `allow(dead_code)` 属性パーサ共通化と性能・エッジケース改善

> 対応 Issue: [#959](https://github.com/FRICK-ELDY/alchemy/issues/959) · 起点: [s-947](s-947-dead-code-ci-and-parallel-retirement.md) レビュー 3 回目フォローアップ

**届ける結果（体感 1 文）:** PR 衛生チェック（`.scripts/check-pr-hygiene.sh`）の `allow(dead_code)` 検査と総数カウントが単一の堅牢な属性パーサに統一され、大量変更・大型ファイル追加・raw string や文字リテラルを含む属性でも高速かつ誤検知なく安定稼働する。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `git merge-base` と `git diff -M --diff-filter=R --name-status` をメインループ前に 1 回だけ計算し、変更 `.rs` ファイル間で共有する | `check-pr-hygiene.sh` 以外の CI スクリプトの高速化 |
| `check_dead_code_allow` と `count_dead_code_attrs` の属性走査・コメント除去・文字列マスク・括弧深さ計算を単一の共通 awk スキャナに統合する | Rust フル構文木（syn 等）による完全なマクロ展開・属性解析 |
| 属性内の raw string（`r#"..."#` 等）・文字リテラル（`'"'`・`'\''` 等）・文字列リテラル内 `)`（`#[allow(reason = "foo (bar)", dead_code)]`）・ブロックコメント（`/* ... */`）でもパーサが崩れないようマスク処理を強化する | `#[cfg_attr(...)]` の条件式の意味評価 |
| `added_lines` を `awk -v` ではなく別ストリーム入力（一時ファイル経由）で渡し、超大型ファイル新規追加時の `MAX_ARG_STRLEN` 超過を回避する | 既存の `allow(dead_code)` の削減実装そのもの |

## 対象ファイル

- `.scripts/check-pr-hygiene.sh`

## 完了条件

- [x] `git merge-base` / rename マップ計算がメインループ前に 1 回のみ実行され、変更 `.rs` ファイル間で共有されている
- [x] `check_dead_code_allow` と `count_dead_code_attrs` が共通の属性スキャナを使用している
- [x] raw string・文字リテラル・文字列内 `)`・ブロックコメント・複数行属性のエッジケーステストで期待どおり判定される
- [x] 超大型ファイル新規追加（数万行）相当でも `MAX_ARG_STRLEN` 超過せず検査が完了する
- [x] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #959` を記載する
