# x0163 test JWKS fixture

**Test-only** RSA material for `live_wt_jwks_lease` (never deploy).

| File | Role |
|:---|:---|
| `jwt.key.pem` | Signs valid guest tickets (`kid` `x0163-test`) |
| `jwks.json` | Published JWKS (`n`/`e` for that key) |
| `forged.key.pem` | Different RSA for negative signature tests |

- `iss`: `alchemy-world`
- Never use outside CI / local harness.
