---
id: s-1220
slug: tier2-text-shaping-cache
status: planned
area: [client]
surface: [desktop, vr]
---

# s-1220 — テキストのシェーピング結果をキャッシュする

> 対応 Issue: [#1220](https://github.com/FRICK-ELDY/alchemy/issues/1220)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)

**届ける結果（体感 1 文）:** 文字の多い画面を更新しても、同じ文字列の組み直しで処理が重くならない。

## 背景

- `client/ui-text/src/tier2/mod.rs` の `layout_glyphs` は呼び出しのたびにシェーピングと確保を行う。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 文字列・サイズ・フォントをキーに、上限付きでシェーピング結果を再利用する | 段落全体のレイアウトキャッシュ |
| フォント変更やアトラスの追い出しで古い結果を使わない | — |
| 呼び出し側が秘密と指定した文字列をキャッシュに残さない | 秘密かどうかの自動判定 |

## 完了条件

- [ ] 同じ入力の 2 回目でシェーピングを省くテストがある
- [ ] キャッシュの上限と無効化のテストがある
- [ ] 秘密文字列を除外するテストがある
- [ ] パスワード欄を描く呼び出し側が秘密として指定する
- [ ] [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/ui-text/src/tier2/`
- `client/app/src/system_ui/paint/gpu_pack.rs`
- `client/app/src/world_ui/bake/text.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
