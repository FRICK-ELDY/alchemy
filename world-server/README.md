# world-server（Slice B.5）

短命 Room Token の発行と JWKS 配信。部屋は AshSqlite（SQLite）で永続化（`World.Repo`）。  
Room API は **auth-server の Bearer JWT 必須**（匿名は既定 OFF）。

## 起動

auth-server を先に上げてから:

```bash
docker compose up -d
# http://localhost:4003/health   # liveness
# http://localhost:4003/ready    # Repo + Keys + seal Port pool (x008b / x008d)
# AUTH_JWKS_URL → host.docker.internal:4002
# ASSETS_JWKS_URL → host.docker.internal:4004  (SpawnTicket; multi-env は必須)
```

SpawnTicket 検証は `ASSETS_JWKS_URL` が指す assets の JWKS のみを信頼する。ポートをずらした環境（例: テスト `:4104`）では必ずその URL を設定すること（未設定の `:4004` 既定に依存しない）。

## 例

```bash
ACCESS=$(curl -s -X POST http://127.0.0.1:4002/api/v1/auth/login \
  -H 'content-type: application/json' \
  -d '{"identifier":"alice","password":"Password1"}' \
  | python3 -c 'import sys,json; print(json.load(sys.stdin)["access_token"])')

curl -s -X POST http://127.0.0.1:4003/api/v1/rooms \
  -H 'content-type: application/json' \
  -H "authorization: Bearer $ACCESS" \
  -d '{"room_id":"local"}'

# x003e: session_pub (Ed25519 32B, base64url no pad) required — embeds as JWT cnf.spk
SPK=$(openssl rand 32 | openssl base64 -A | tr '+/' '-_' | tr -d '=')
curl -s -X POST http://127.0.0.1:4003/api/v1/rooms/local/tokens \
  -H 'content-type: application/json' \
  -H "authorization: Bearer $ACCESS" \
  -d "{\"role\":\"host\",\"session_pub\":\"${SPK}\"}"
```

設計の正本: [`.workspace/0_doc/architecture/world-server.md`](https://github.com/FRICK-ELDY/alchemy/blob/main/.workspace/0_doc/architecture/world-server.md)
