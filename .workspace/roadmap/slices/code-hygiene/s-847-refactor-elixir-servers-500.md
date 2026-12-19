---
id: s-847
slug: refactor-elixir-servers-500
status: planned
area: [world, assets, auth]
depends_on: []
---

# s-847 — 500 行ルールへ適合: Elixir サーバー（world・assets・auth）の分割

対応 Issue: [#847](https://github.com/FRICK-ELDY/alchemy/issues/847) · 親計画: [500行ルール リファクタリング計画](../../memo/file-size-500-refactor-slice-plan.md)

## 届ける結果

10 ファイルを既存ファサードを維持したままサブモジュールへ分割し、呼び出し側と HTTP 契約を変えずに全ファイルを 500 行以下へ収める。（体感の変化はなし。構造整理のみ）

## 保証する / 保証しない

- **保証する**:
  - 対象ファイルおよび新設サブモジュール（`*_test.exs` を除く）が 500 行以下に収まる
  - 公開関数・ファサード・`router.ex` のルート URL・レスポンス形式を変えない（構造の移動のみ）
  - `@moduledoc` / `@doc` / `@spec` の記述と `mix format` による整形
- **保証しない**:
  - 機能追加・バグ修正・性能改善（別スライスで扱う）
  - Hex 依存の追加・更新
  - `*_test.exs` 自体の 500 行以下化（CI の判定対象外）

## 対象ファイル（10 件）

| 対象ファイル | 総行数 | 本体行数 | インラインテスト行数 |
|:---|---:|---:|---:|
| `world-server/lib/world/rooms/scene/save_patches.ex` | 780 | 780 | 0 |
| `world-server/lib/world/rooms.ex` | 742 | 742 | 0 |
| `world-server/lib/world_web/controllers/room_controller.ex` | 586 | 586 | 0 |
| `world-server/lib/world/rooms/lease.ex` | 516 | 516 | 0 |
| `world-server/lib/world/rooms/lease/succession.ex` | 509 | 509 | 0 |
| `assets-server/lib/assets/vcs.ex` | 750 | 750 | 0 |
| `assets-server/lib/assets/blobs.ex` | 735 | 735 | 0 |
| `assets-server/lib/assets/prefab/payload.ex` | 675 | 675 | 0 |
| `assets-server/lib/assets/vcs/push/validation.ex` | 572 | 572 | 0 |
| `auth-server/lib/auth/accounts.ex` | 688 | 688 | 0 |

## 分割方針

- 既存モジュールを公開ファサードとして維持し（`defdelegate` または明示委譲）、呼び出し側と `router.ex` のルート URL を変更せず、保証の単位でサブモジュールへ分割する。
- 新規サブモジュールには `@moduledoc`（保証・非保証）と公開関数の `@doc` / `@spec` を記述する。
- 作業後に `mix format` を実行し、`mix format --check-formatted` が緑であることを確認する。

## 完了条件

- [ ] 対象ファイルおよび新設サブモジュール（`*_test.exs` を除く）がすべて 500 行以下である
- [ ] `.scripts/check-pr-hygiene.sh` がエラーなしで通過する
- [ ] lint が緑である（Elixir: `mix format --check-formatted`）
- [ ] 公開 API・振る舞い・テストの期待値が変わっていない（構造の移動のみ）
- [ ] 検証 `cd world-server && mix test` が緑である
- [ ] 検証 `cd assets-server && mix test` が緑である
- [ ] 検証 `cd auth-server && mix test` が緑である
- [ ] 完了 PR で本スライスの `status` を `done` に更新し、PR 本文に `Closes #847` を記載する
