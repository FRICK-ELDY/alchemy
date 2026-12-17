# alchemy_auth_client

Shared auth-server JWKS cache + user JWT verify for Alchemy **world** / **assets** (x002f / P3-4 / **x008c**).

Path dependency from `world-server` and `assets-server` (`../shared/alchemy_auth_client`).
Not published to Hex.

Client IP / trusted proxies live in [`alchemy_client_ip`](https://github.com/FRICK-ELDY/alchemy/tree/main/shared/alchemy_client_ip) (x004b) — not here.

**JWKS (x008c / #310):** fetch failures stamp the same cooldown as successes; `signer_for_kid` miss path replies from cache only (async refresh, in-flight coalesced). After a fetch leaves the signer cache empty (HTTP error **or** 200 with no usable RSA keys), a background timer retries with exponential backoff (cap 30s) so a late-starting auth is picked up without demand-driven traffic; empty cache stays fail-closed (401). With `auth_jwks_fetch_on_start: false`, no timer until the first miss/`refresh` leaves the cache empty. Does not implement host soft/hard TTL.

```elixir
{AlchemyAuthClient.Jwks, otp_app: :world, name: World.Auth.Jwks}
AlchemyAuthClient.Verify.verify(token, otp_app: :world, jwks: World.Auth.Jwks)
```
