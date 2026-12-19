---
id: x010b
slug: assets-ci-build-hermetic
status: done
---

# x010b — assets CI `_build` の状態依存を潰す（P2-3）

> **ID:** `x010b` · **slug:** `assets-ci-build-hermetic` · **status:** `done` · **area:** `[ci, assets]` · **depends_on:** `[x00d1]`  
> **優先度:** improvement-plan 2026-11-18 **P2-3**

目標: ローカル `ci.sh assets` が永続 CI `_build` volume の持ち越しで `redefining module` → `--warnings-as-errors` 初回 FAIL しないようにする。

根拠: [improvement-plan-2026-11-18.md](../../0_doc/evaluation/improvement-plan-2026-11-18.md) P2-3 · [specific-weaknesses-2026-11-18.md](../../0_doc/evaluation/specific-weaknesses-2026-11-18.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ローカル `run_assets_docker` は先頭で `mix clean --deps` し、持ち越し `_build` の stale dep `.app` / test-support beam で `deps.get` や `-Werror` が落ちない | Elixir 1.19 credo 型検査クラッシュの根治 |
| CI 用 named volume `alchemy-ci-assets-{deps,build}` は開発用 `assets_{deps,build}` と分離（x00d1）。匿名 `_build` は不採用（`compose run --rm` は匿名 volume を消さず dangling が増える） | beam の実行間キャッシュ（毎回 `clean --deps` のため再コンパイルする。Hex 取得キャッシュは `deps` volume に残る） |
| Git Bash でも `-v …:/app/{deps,_build}` の宛先が Windows パスへ化けない（`MSYS_NO_PATHCONV=1`） | PowerShell 直叩きの compose 引数互換（正本入口は `ci.sh` / Git Bash） |
| GHA assets も先頭で `mix clean --deps`（ローカルと同型）。`actions/cache` は **`deps` のみ**。key/restore-keys は `…-deps-x010b-`（旧 `…-assets-mix-` の deps+_build アーカイブを拾わない） | 旧 key アーカイブの削除；`deps` cache の無効化 |
| | `ci-assets-local.sh` のステップ列が `ci.sh` と同一であること（揃えるのは volume / clean / CAS / MSYS のみ） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `ci.sh` / `ci-assets-local.sh`: named CI volumes + `mix clean --deps` + `MSYS_NO_PATHCONV` | **done** |
| 2 | GHA assets: `mix clean --deps` + cache path/`key` を deps-only（`…-deps-x010b-`） | **done** |
| 3 | improvement-plan P2-3 closed + ci.md 更新 | **done** |

## 完了条件

1. `.scripts/ci.sh` の assets 経路が `-Werror` 前（かつ `deps.get` 前）に `mix clean --deps` する。
2. `_build` は named `alchemy-ci-assets-build`（匿名 volume にしない。dangling 回避）。
3. improvement-plan P2-3 が **完了（x010b）** 表記。
4. 減点根拠の主戦場は**ローカル** `ci.sh`。GHA は同型の保険として `mix clean --deps` を足し、cache は Hex 取得用に `deps` のみ残す。

## トレードオフ（意図）

- **選ぶ**: named `_build` + 毎回 `mix clean --deps` → dangling 無し・状態依存無し・Hex 再取得なし。beam 再コンパイルの壁時計は許容。
- **選ばない**: 匿名 `_build`（compose `--rm` では volume が残り、prune 運用が要る）。

## やらない

- auth / world CI の同型変更（本件の減点対象外 → 後続 [x0114](x0114-auth-world-ci-volumes.md) で実施）
- GitHub Actions の `deps` cache 無効化（`_build` を cache しないことはやる）
- 匿名 `_build` + `docker volume prune` 運用手順の常設

← [目次](../README.md) · [x00d1](x00d1-p2-hygiene-docs-ci-glb.md) · [improvement-plan](../../0_doc/evaluation/improvement-plan-2026-11-18.md)
