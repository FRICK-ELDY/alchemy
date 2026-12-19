---
id: x010f
slug: auth-http-burst-rate-limit
status: done
---

# x010f — auth / world HTTP 短長窓 rate limit（#363）

> **ID:** `x010f` · **slug:** `auth-http-burst-rate-limit` · **status:** `done` · **area:** `[auth, world, docs]` · **depends_on:** `[x0071, x00d2, x0088]`  
> **優先度:** GitHub [#363](https://github.com/FRICK-ELDY/alchemy/issues/363)（ゲスト token / `GET /rooms` バーストで 429 が出ない）

目標: 既存の分単位長窓に加え、**短窓（既定 10s）** を認証・一覧系 HTTP に載せ、秒未満の連打でも 429 + `retry-after` を返す。dev の長窓 300/分は DX のため残し、短窓は環境共通の床とする。

根拠: Issue #363 · [x0088](x0088-allocation-subject-throughput.md)（短長窓の先行）· [x0071](x0071-world-rate-limit-room-cap.md) / [x00d2](x00d2-catalog-rl-epoch-api.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| auth: `login` / `register` / `refresh` / `forgot_password` / `resend_verification` / `reset_password` / `verify_email` は軸ごと **短窓→長窓**；超過は 429 + `retry-after` | `/me`・logout・change-password・`/internal/*`・Social の短窓 |
| world: `room_token` / `room_catalog` は IP + user で短長窓；Issue 再現（≈40 回 / 0.3s）で 429 | host-token / visibility / create の短窓（長窓のみ継続） |
| 短窓は `config.exs` / `dev.exs` とも本番相当の床（長窓だけ dev で緩い） | 分散ノード横断カウンタ；トークンバケット滑らかさ；WAF |
| axis に `:short` が無い設定は従来どおり長窓のみ（後方互換） | prod で短窓を外す専用フラグ（緩めるなら `*_SHORT_LIMIT` を大きくする） |

---

## 設計（要点）

| 項目 | 内容 |
|:---|:---|
| 窓 | 長: 既存 `limit`/`period_ms`。短: 任意 `short: %{limit, period_ms}`（既定 10_000ms） |
| ETS | 長バケット既存名 + `*_short`（cleanup は `{action, axis, :short}`） |
| 順序 | 軸ごと短→長。短で拒否したら長は消費しない |
| 既定短窓 | login IP≤8 / id≤3；token IP≤15 / user≤8；catalog IP≤20 / user≤12（いずれも 10s） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `AlchemyRateLimit` cleanup 短窓 + auth/world buckets/plugs/config | **done** |
| 2 | 短窓 429 否定系テスト（token / catalog / login） | **done** |
| 3 | architecture / trust-boundary 追随 | **done** |

---

## 完了条件

1. guest `POST …/tokens` を短窓超で連打 → 429 + `retry-after`
2. `GET /rooms` を短窓超で連打 → 429
3. `POST /api/v1/auth/login` を短窓超で連打 → 429
4. `:short` 無しの既存テスト設定は従来どおり通る
5. 保証表とコードが一致

## やらない

- host-token / scene / PlaceRead の短窓
- Social mutate 短窓
- Hex 新規パッケージ / Hammer 導入

## 関連

- [#363](https://github.com/FRICK-ELDY/alchemy/issues/363)
- [x0088-allocation-subject-throughput.md](x0088-allocation-subject-throughput.md)
- [x0071-world-rate-limit-room-cap.md](x0071-world-rate-limit-room-cap.md)
- [x00d2-catalog-rl-epoch-api.md](x00d2-catalog-rl-epoch-api.md)

← [目次](../README.md)
