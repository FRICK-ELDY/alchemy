---
id: s-1124
slug: auth-friends-check-read-ratelimit
status: planned
area: [auth]
---

# s-1124 — `auth-server` `/api/v1/social/friends/check` 専用読取レート制限バケット追加

> 対応 Issue: [#1124](https://github.com/FRICK-ELDY/alchemy/issues/1124)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** `POST /api/v1/social/friends/check` が専用の読取レート制限バケットで保護され、Follow / Friendship 変更枠を枯渇させることなくフレンド関係の列挙・高頻度ポーリング乱用を `429` で抑止できる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `auth-server` に既存の `:social_mutate`（30/min user, 60/min IP）とは完全に独立した読取専用バケット `:social_read`（`social_read_ip`・`social_read_user` および任意短期バースト窓、`shared/alchemy_rate_limit` 再利用）を追加し、`POST /api/v1/social/friends/check` へ適用する | Follow / Friendship 変更エンドポイント（`:social_mutate`）や認証エンドポイントの既存しきい値緩和 |
| 読取上限超過時に `429` と `Retry-After` ヘッダを返し、かつ `:social_mutate` バケットを 1 回も消費しないことを保証する | 複数ノード分散 Redis レート制限の導入や新規 Hex パッケージ追加 |
| Telemetry イベントおよびログ（`auth.rate_limit.throttle`）に JWT・ユーザー秘密・生トークンを一切出力しない | `POST /api/v1/social/friends/check` のレスポンス JSON スキーマや認証要件の変更 |

## 完了条件

1. `auth-server/lib/auth/rate_limit.ex` に `social_read_ip`・`social_read_ip_short`・`social_read_user`・`social_read_user_short`（設定キー `{:social_read, :ip}` / `{:social_read, :user}`）を追加し、`config/` に既定しきい値（通常ポーリングを阻害せず列挙バーストを止める値、`:social_mutate` より高めの読取枠）を定義する。
2. `auth-server/lib/auth_web/plugs/rate_limit.ex` と `auth-server/lib/auth_web/router.ex` で `POST /api/v1/social/friends/check`（`SocialController :check_friends`）を専用パイプライン（または `:social_read` アクションマッピング）へ接続し、認証済み `user_id` とクライアント IP の両軸でレート制限を適用する。
3. `auth-server/test/` に以下を検証するテストを追加する:
   - `POST /api/v1/social/friends/check` のバースト連打で `429` と `Retry-After` が返ること。
   - `friends/check` で `429` に達した直後でも、同一ユーザー・同一 IP の Follow / Friend 変更（`:social_mutate`）が正常に通ること（バケット分離証明）。
   - 未認証リクエストが従来どおり `401` で拒否されること（認証境界の非弱体化）。
4. `auth-server` の `mix test` と `mix format` が緑である。
5. [04_auth_server.md](../../../0_doc/architecture/current/04_auth_server.md)（および必要箇所の [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)）の `/friends/check` レート制限未適用記述を更新する。

## 主変更境界

- `auth-server/lib/auth/rate_limit.ex`
- `auth-server/lib/auth_web/plugs/rate_limit.ex`・`auth-server/lib/auth_web/router.ex`
- `auth-server/config/{config.exs,runtime.exs,test.exs}`
- `auth-server/test/auth_web/controllers/`・`auth-server/test/auth_web/plugs/`
- `.workspace/0_doc/architecture/current/04_auth_server.md`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
