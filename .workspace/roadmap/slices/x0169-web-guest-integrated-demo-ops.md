---
id: x0169
slug: web-guest-integrated-demo-ops
status: done
---

# x0169 — Web Guest 一体デモ運用（Compose KEEP + Chrome 手順）

> **ID:** `x0169` · **slug:** `web-guest-integrated-demo-ops` · **status:** `done` · **area:** `[relay, docs]` · **surface:** `[web]` · **depends_on:** `[x0168]`  
> **Issue:** [#690](https://github.com/FRICK-ELDY/alchemy/issues/690) · **PR:** [#691](https://github.com/FRICK-ELDY/alchemy/pull/691)

体感 1 文: `make web-guest-demo-up` で本番経路スタックが残り、Chrome 用 URL が印字される。

根拠: [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md) · x0168 後の人手デモ散在

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 1 コマンドで auth+world+zenohd+relay-site を KEEP 起動 | Chrome / Playwright CI |
| `certhash` 付き Chrome URL を stdout に印字 | Windows Docker Desktop の host network |
| `WT_GATEWAY_ORIGINS` に world Origin | Host put なしの canvas ラベル帯 |
| up 時に既定 room を seeds login で ensure | CDN・非 loopback Gateway |
| `make` up / url / down | AUTH_CORS を任意 Origin に自動追従 |

## 完了条件

1. [x] `.scripts/web-guest-demo-{up,url,down}.sh` + `make` ターゲット。
2. [x] `client/web-guest/static/README.md` に一体デモ正本。
3. [x] architecture / slice-plan 更新。

## 実装メモ

- スモーク（teardown あり）は壊さない。KEEP 専用スクリプトを追加。
- Linux / WSL2 前提（relay-site host network）。
- up は login→`POST /api/v1/rooms`（409 再利用）で `ROOM_ID` を ensure してから URL を印字。

← [分割計画](../memo/web-guest-slice-plan.md) · [x0168](x0168-web-guest-relay-site-docker.md)
