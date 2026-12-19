---
id: x0114
slug: auth-world-ci-volumes
status: done
---

# x0114 — auth / world CI 専用 volume（P1-3）

> **ID:** `x0114` · **slug:** `auth-world-ci-volumes` · **status:** `done` · **area:** `[ci, auth, world]` · **depends_on:** `[x010b]`  
> **優先度:** improvement-plan P1-3（2026-12-02）

目標: ローカル `ci.sh auth` / `ci.sh world` が開発用 compose の `auth_{deps,build}` / `world_{deps,build}` を共有せず、開発コンテナ並走でも初回から緑になるようにする。

根拠: [improvement-plan-2026-12-02.md](../../0_doc/evaluation/improvement-plan-2026-12-02.md) P1-3 · [specific-weaknesses-2026-12-02.md](../../0_doc/evaluation/specific-weaknesses-2026-12-02.md) · [x010b](x010b-assets-ci-build-hermetic.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ローカル `run_auth_docker` / `run_world_docker` は CI 専用 named volume `alchemy-ci-{auth,world}-{deps,build}` を使い、開発用 `auth_*` / `world_*` と分離する | shared CI の同型変更（既に `alchemy-ci-shared-*`） |
| 先頭で `mix clean --deps` し、持ち越し `_build` の stale dep `.app` / test-support beam で `deps.get` や `-Werror` が落ちない | Elixir 1.19 credo 型検査クラッシュの根治 |
| 匿名 `_build` は不採用（`compose run --rm` は匿名 volume を消さず dangling が増える） | beam の実行間キャッシュ（毎回 `clean --deps` のため再コンパイルする。Hex 取得キャッシュは `deps` volume に残る） |
| Git Bash でも `-v …:/app/{deps,_build}` の宛先が Windows パスへ化けない（`MSYS_NO_PATHCONV=1`） | PowerShell 直叩きの compose 引数互換（正本入口は `ci.sh` / Git Bash） |
| GHA auth / world も先頭で `mix clean --deps`（ローカルと同型）。`actions/cache` は **`deps` のみ**。key/restore-keys は `…-deps-x0114-`（旧 `…-{auth,world}-mix-` の deps+_build アーカイブを拾わない） | 旧 key アーカイブの削除；`deps` cache の無効化 |
| | `ci-world-local.sh` のステップ列が `ci.sh` と同一であること（揃えるのは volume / clean / pollution env / MSYS のみ） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `ci.sh` / `ci-world-local.sh`: named CI volumes + `mix clean --deps` + `MSYS_NO_PATHCONV` | **done** |
| 2 | GHA auth / world: `mix clean --deps` + cache path/`key` を deps-only（`…-deps-x0114-`） | **done** |
| 3 | improvement-plan P1-3 closed + ci.md 更新 | **done** |

## 完了条件

1. `.scripts/ci.sh` の auth / world 経路が `-Werror` 前（かつ `deps.get` 前）に `mix clean --deps` する。
2. `_build` は named `alchemy-ci-{auth,world}-build`（匿名 volume にしない。dangling 回避）。
3. 開発用 compose volume と CI volume が分離され、`ci.sh all` を開発コンテナ並走でも初回緑を狙える。
4. improvement-plan P1-3 が **完了（x0114）** 表記。

## トレードオフ（意図）

- **選ぶ**: named `_build` + 毎回 `mix clean --deps` → dangling 無し・状態依存無し・Hex 再取得なし。beam 再コンパイルの壁時計は許容（assets / x010b と同型）。
- **選ばない**: 匿名 `_build`（compose `--rm` では volume が残り、prune 運用が要る）。

## やらない

- shared CI の再設計（既に CI 専用 named volume）
- 実行中コンテナの同名 volume 検出警告（任意改善・本件完了条件外）
- GitHub Actions の `deps` cache 無効化（`_build` を cache しないことはやる）

← [目次](../README.md) · [x010b](x010b-assets-ci-build-hermetic.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-12-02.md)
