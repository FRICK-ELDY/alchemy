---
id: s-943
slug: world-docker-ci-web-guest-static
status: done
area: [world, ci]
---

# s-943 — ローカル CI（`ci.sh world`）の `WebGuestStaticTest` 3 件失敗解消（評価 W6）

> 対応 Issue: [#943](https://github.com/FRICK-ELDY/alchemy/issues/943) · 起点: [improvement-plan-2026-12-22.md](../../../0_doc/evaluation/improvement-plan-2026-12-22.md)（P1-2 / W6）

**届ける結果（体感 1 文）:** ローカル Docker 環境で `./.scripts/ci.sh world` を実行したとき、`WebGuestStaticTest` の 3 件を含め全テストが 0 failures で通過するようになる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server/docker-compose.yml` に `../client/web-guest/static/public` を読み取り専用マウントし、`ALCHEMY_WEB_GUEST_STATIC_DIR` 経由で `WebGuestStaticTest` へ渡す（`protocol/testdata` と同型の解決） | `WebGuestStaticTest` のテスト削除・無効化・スキップによる緑化（`guardrails.mdc` で禁止） |
| 環境変数未設定時は従来のリポジトリ相対パスへフォールバックし、どちらも存在しない場合は黙って通さず明示的に失敗させる | Web Guest の静的配信仕様や CSP 契約自体の変更 |

## 対象ファイル

- `world-server/docker-compose.yml`
- `.scripts/ci.sh`
- `world-server/test/support/web_guest_static_dir.ex`
- `world-server/test/world_web/plugs/web_guest_static_test.exs`
- `world-server/test/world_web/plugs/web_guest_static_dir_test.exs`

## 完了条件

- [x] `world-server/docker-compose.yml` に `client/web-guest/static/public` の ro マウントと環境変数が設定されている
- [x] ローカルで `./.scripts/ci.sh world` が 0 failures で通過する
- [ ] GitHub Actions の `world` CI も引き続き緑である
- [x] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #943` を記載する
