# auth-server

> **正本コード**: リポジトリ直下 [`auth-server/`](../../../auth-server/)  
> **ステータス**: alchemy-engine から移植済み（Slice A）

## 図上の位置

[overview.md](overview.md) の運営側コア — JWT / JWKS の SSoT。

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| ユーザー ID（JWT `sub` = UUID）の発行・検証 | Room Token（world-server の責務） |
| `GET /.well-known/jwks.json` による公開鍵配信 | Zenoh ACL / リレー割当 |
| 登録・ログイン・Refresh・ログアウト | グループ / Block / フォロー承認制 |
| **s-1189**: 失効の失敗を成功として扱わない。ログアウトは Refresh Token と Access Token の両方の失効を必ず試み、どちらかが失敗したら `422`（Refresh Token の指定なし・該当なし・別ユーザーのもの・失効済みと、同時のログアウトで失効済みの Access Token は成功）。再利用検知でファミリーを失効できなかったときも応答は `401` のまま。退会は失効に失敗したら全体を巻き戻して `422`。いずれの失敗も `error` ログに出し、理由は例外の種類と SQLSTATE だけを載せる（トークンの平文・ハッシュ・JWT は載せない） | 失敗した失効の自動再試行；DB に接続できずトランザクションを始められないときの退会の `422` と専用ログ（`500` になる。退会は確定しない）；Access Token だけが失効したあとの同じ要求の再送による Refresh Token の失効（`401` になる。残った Refresh Token は無操作期限か別経路の失効まで有効）；失敗の詳細をクライアントへ伝えること |
| **x0145**: 申告 `birthday` から算出した JWT `age_tier`（`minor` / `adult`）の一貫適用、および13歳未満登録拒否ゲートの**存在**（検証時 `age_tier` 欠落は拒否） | 申告の真実性・なりすまし防止・保護者同意・公的年齢証明；JWT への `birthday` / `p2p_allowed` 載荷；ゲート導入前13歳未満行のログイン／JWT発行停止；発行済み JWT の `age_tier` 鮮度（TTL 内は発行時固定）；デプロイ直後の旧トークン一斉失効を避けること |
| **x014a**: JWT に**同意済み** `tos_version`（検証時の欠落・不正は拒否・古い版は auth 内では有効）。`GET /api/v1/auth/tos`（公開版・版固定 URL）と `POST /api/v1/auth/tos`（client が**提示した版**＋`tos_agreed=true`・公開版と一致のときのみ `tos_agreed_at` / `tos_version` 更新→新 access JWT（`exp` は提示 JWT を超えず、提示 JWT は失効させる＝延長・複製なし）・refresh token なし・不一致は 409 で最新版を返し履歴不変）。公開版は `config :auth, tos_version / tos_url`（prod は env `TOS_VERSION` + `TOS_URL` のセット上書き）。手順: [tos-version-publish.md](../manual/tos-version-publish.md) | 規約同意だけでの適法性・保護者同意；版ごとの同意履歴（最新 1 件のみ）；発行済み JWT の `tos_version` 鮮度（TTL 内は発行時固定）；デプロイ前発行 JWT（`tos_version` なし）は 401 で再ログインが必要；world 側の要求版照合（world の責務） |
| Follow（有向）+ Friendship（相互フォロー時のみ申請→accept）（x0033） | 関係グラフを JWT に載せること |
| unfollow は同一トランザクションで Follow 削除＋Friendship 解除 | Room Token の即時失効（world TTL） |
| **x00d7**: 全 `unfollow` / `unfriend` 成功が同一 TX で `relation_outbox` を残し、2hop 影響 owner を載せて world へ再送（2xx まで） | 既発行 Room Token JWT の即時失効；影響集合の厳密最小性（過回転可） |
| S2S `GET /internal/v1/access`（visibility 判定・x0034/x0035）。**公網 Tunnel では `/internal/*` を 404**（x0043・LAN S2S は対象外） | Room の `visibility` 永続（world） |
| prod は `AUTH_INTERNAL_TOKEN` 必須（未設定は起動失敗） | 既定 `"dev-internal-token"` を prod に残すこと |
| Social mutate は IP + user の rate limit（x0043・429）；`POST /api/v1/social/friends/check` は独立した読取専用バケット `:social_read`（IP + user・短長窓・429 + `retry-after`・s-1124）で `:social_mutate` を消費しない | アクション別細粒度バケット（mutate 側）；複数ノード分散共有カウンタ |
| 資格情報 HTTP（login / register / refresh / forgot / resend / reset / verify）は軸ごと短窓→長窓（x010f・429 + `retry-after`） | `/me`・logout・Social mutate の短窓；分散共有カウンタ |
| `GET /health` は liveness；`GET /ready` は Repo + Token.Keys（x008b・未認証）。e2e compose は auth のみ `/ready` healthcheck（world/assets の compose healthcheck は後回し） | メール送信経路・外部 IdP の疎通；`/ready` の公網レート制限 |
| **s-963 / s-966**: 運営設定（`OPERATOR_ID`＝UUID、`OPERATOR_DISPLAY_NAME`＝非空、`OPERATOR_HANDLE_DOMAIN`＝小文字 ASCII DNS 名・2 ラベル以上・253 文字以下・スキーム／`/`／`:`／IP／先頭ラベル `auth`・`world`・`assets`・`relay`・`www` を拒否）を起動時検証（不正・片欠けは fail-fast、全未設定は従来どおり起動）。設定有効時は認証済み `GET /api/v1/auth/me` に自己申告 `operator: %{operator_id, display_name, handle_domain}` を追加（未設定時はキー省略）。さらに認証不要・IP レート制限付きの `GET /api/v1/operator` を公開し、設定時は `{"schema_version": 1, "operator_id", "display_name", "handle_domain"}` の 4 項目のみ（内部 URL・秘密情報・`verified` 等の公認フラグなし）、未設定時は `404`（`errors.code == "operator_not_configured"`）を返す。既存 `jwt_issuer`（`alchemy-auth`）不変 | DNS / ドメイン所有権の機械的検証・公認フラグ（`verified` 等）付与；サーバー永続データ側の `operator_id` 起動時照合；`/.well-known/` 公網標準登録・WebFinger |


## 契約

- JWT: RS256、`iss` / `aud` / `kid`（JWK thumbprint）
- engine 側検証契約は alchemy-engine の `jwt-jwks-engine-contract.md` を参照（本リポへの全文移設は後続）

### Social（x0033）

| Method | Path | Auth | 内容 |
|:---|:---|:---|:---|
| POST | `/api/v1/social/follows/:user_id` | Bearer | follow |
| DELETE | `/api/v1/social/follows/:user_id` | Bearer | unfollow（pending / accepted とも解除） |

| POST | `/api/v1/social/friend-requests/:user_id` | Bearer | Mutual 必須。非 Mutual → 422 `not_mutual` |
| POST | `/api/v1/social/friend-requests/:user_id/accept` | Bearer | addressee のみ |
| POST | `/api/v1/social/friend-requests/:user_id/reject` | Bearer | 当事者 |
| DELETE | `/api/v1/social/friends/:user_id` | Bearer | unfriend |

### World notify outbox（x00a0 / **x00d7** / **x0111**）

- Social revoke 成功時: mutation 前に影響 owner（`{a,b} ∪ friends ∪ followees`）を計算し、同一 TX で `relation_outbox` INSERT
- Dispatcher（本番 HTTP・Endpoint より前に起動）が `FOR UPDATE SKIP LOCKED` で claim（`attempts` +1 + lease）し、`POST {WORLD_INTERNAL_URL}/internal/v1/relation_changed` を 2xx まで再送（body: `event_id` / `sub_a` / `sub_b` / `reason` / `affected_owner_subs`）
- 周期 `:drain` タイマーは常に 1 本。social 後の `kick/0` は別メッセージで即時 drain し、新しいポーリング連鎖を増やさない（x0111）
- loopback Prometheus に `relation_outbox` の pending / oldest next_attempt age / max attempts を出す（drain 後更新）
- `delivered` 行は保持期限あり（既定 7 日で purge・無期限監査ログではない）
- テスト stub は commit 後同期配送し `delivered` にする

### S2S Access（x0034）

| Method | Path | Auth | 内容 |
|:---|:---|:---|:---|
| GET | `/internal/v1/access?owner_sub=&viewer_sub=&visibility=` | `x-alchemy-internal-token` | `{allowed: bool}` |

`visibility`: `lan` \| `private` \| `friends` \| `friends_plus` \| `followers` \| `followers_plus` \| `public`  
（`lan` の経路判定は world。auth は関係ゲートを常に open。）


## 起動（Docker）

ローカル開発:

```powershell
cd auth-server
docker compose up -d
# http://localhost:4002/health
# http://localhost:4002/ready
# http://localhost:4002/.well-known/jwks.json
```

**公開 / Tunnel（x001e）:** `docker-compose.prod.yml`（release）のみ。`MIX_ENV=dev` を Cloudflare の後ろに置かない（`/dev/mailbox` 乗っ取り経路）。手順: [`edge/cloudflared/README.md`](../../../edge/cloudflared/README.md)。  
**prod S2S（x003b）:** `.env.prod` に `AUTH_INTERNAL_TOKEN`（world と一致）。`make smoke-prod-compose` で compose config を検証。

シードアカウント（`priv/repo/seeds.exs`・**dev のみ**）: 成人 `alice` / `bob` / `carol` / `admin`、未成年 `minnie`（シード時点で 15 歳 → `age_tier: "minor"`。既存行はスキップするため約 3 年でボリューム再作成が必要）、パスワード `Password1`。prod compose は seed しない。

**推奨起動は全 OS とも Docker Compose**。  
Windows ホスト直の `mix compile` は `argon2_elixir` に Visual C++ Build Tools（nmake）が必要。

ワイヤ契約の正本は [`protocol/`](../../../protocol/)（client 外）。
