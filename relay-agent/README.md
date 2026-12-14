# alchemy-relay-agent（x004e / x0068 / x0088 / x0157 / P0-4 / P1-5）

軽量 Relay Agent:

- **ネイティブ互換**: Allocation Token + client CSR → 短命 mTLS client 証明書（鍵は返さない）
- **Web Guest 案 A′（x0157）**: WT ticket + CSR → world JWKS / protocol claim 検証 → 拠点 CA 署名

| | 役割 |
|:---|:---|
| **relay-server** | zenohd の設定・待受（空間同期の仲介）→ [`relay-server/`](../relay-server/) |
| **relay-agent** | Token / WT ticket 検証 → CSR 署名のみ（本ディレクトリ） |

WAN 推奨経路は world 発行 mTLS（[x0066](../.workspace/roadmap/slices/x0066-ephemeral-mtls-world-issue.md)）。本 Agent の Allocation allocate は互換フォールバック。**Web 経路は world へ署名を寄せず**、本 Agent の `POST /v1/wt/allocate` が拠点 CA（[trust-boundary.md](../.workspace/0_doc/architecture/trust-boundary.md) D4d）。

## 保証 / 非保証

| 保証 | 非保証 |
|:---|:---|
| `POST /v1/allocate` で `aud=alchemy-relay` を world JWKS 検証（soft + **hard TTL**） | CCU / Mbps QoS |
| **`POST /v1/wt/allocate`（x0157）**: `wt_ticket` + `csr_pem` + binding `room_id`/`wire_cap` 必須。ticket を world JWKS + [`alchemy_protocol::wt_ticket`](../protocol/testdata/wt_ticket/) で検証し、不一致・無 ticket・改ざんは **4xx で署名しない** | Gateway / Zenoh 結線（[x0158](../.workspace/roadmap/slices/x0158-wt-gateway-zenoh-echo.md)） |
| WT guest cert: CN=`alchemy-guest`（WAN ACL）；Subject に `UID=<sub>`、あれば `serialNumber=<spk_hash>`。監査ログに `ticket_jti` | Kick 即時（[x015c](../.workspace/roadmap/slices/x015c-web-gateway-kick-revoke.md)） |
| **`csr_pem` 必須**（欠落 / `null` / 空白 → 400 `csr_pem_required`）・CSR Subject 無視・ネイティブ CN=`alchemy-host` / `alchemy-guest` 強制（openssl `-subj`） | L7 Zenoh プロキシ |
| 応答に **秘密鍵無し**（`key_pem` 廃止）。`expires_in=300` と **NotAfter ≈ 300s** | マルチリレー発見 |
| 非 loopback cleartext bind は **起動拒否**（`127.0.0.1` / `localhost` / `::1` のみ） | TLS 終端付き非 loopback 待受 |
| Body ≤ 16 KiB、allocate 同時 ≤ 8（health 除外）、接続 ≤ 32、`jti` は issue 前に reserve（失敗時 release）、**per-kid** unknown-kid cooldown（上限 256・満杯時 FIFO 追い出し） | プロセス全体 cooldown |
| JWT 成功後・openssl 前に **sub + peer IP** の epoch 固定窓（`unix_ms/period_ms`、Elixir `AlchemyRateLimit` 同型。既定 10s: sub≤3 / IP≤8、60s: sub≤10 / IP≤30）。超過は **429** + `Retry-After`（[x0088](../.workspace/roadmap/slices/x0088-allocation-subject-throughput.md)） | 分散共有カウンタ；token-bucket；`X-Forwarded-For` |
| loopback / SSH tunnel 配備では peer がほぼ `127.0.0.1` のため **IP 軸は事実上プロセス全体上限**（sub 軸が主体別の本命） | 実クライアント IP の推定 |
| 任意 loopback `GET /metrics`（`throttled_total{axis}`；WT 成功/失敗カウンタ。`ticket_jti` は **ログのみ**・label に載せない） | `sub` / IP / `jti` を metrics label 値に載せること |
| **起動時に `openssl version` を確認**し、OpenSSL 3.4 未満・LibreSSL・取得不能なら見つかった版と要件を示して起動拒否（fail-closed。期限・CN の検証は緩めない） | フラグ対応の実機プローブ（版番号のみ判定。3.4 未満へ機能だけ移植した配布物も拒否される） |
| `GET /health`；`make ci-relay` / GitHub Actions | |

## 前提: OpenSSL 3.4+

署名は `openssl x509 -req -not_before … -not_after …` を使う。これらのフラグは OpenSSL **3.4** 以降にしか無い。

| 環境 | 既定の OpenSSL | 対応 |
|:---|:---|:---|
| Ubuntu 24.04 | 3.0.x（**不可**） | 3.4+ を別途用意し `OPENSSL_BIN` で指す（ソースビルド等）。または Ubuntu 26.04 以降を使う |
| Ubuntu 26.04 | 3.4+ | そのまま可。GitHub Actions `ubuntu-latest` では、ゲート導入前から実署名テスト（`-not_before` / `-not_after`）が通っており、3.4+ であることを確認済み（runner の版は固定していない。変われば新ゲートが理由付きで CI を落とす） |
| Windows（Git for Windows 同梱） | 同梱版に依存（3.2.3 は**不可**）。標準インストールは `Git\usr\bin` を PATH に出さないため、PowerShell では `openssl` が見つからない | Git を更新するか 3.4+ を入れ、`OPENSSL_BIN`（例: `C:\Program Files\Git\usr\bin\openssl.exe`）を**明示**。`cargo test` は Git / OpenSSL-Win64 の既定パスも探すが、`cargo run` は PATH の `openssl` か `OPENSSL_BIN` のみ |
| macOS | 既定 `/usr/bin/openssl` は LibreSSL（**不可**）。Homebrew の `openssl@3` は keg-only で既定では PATH に出ないため、何も設定しないと常に LibreSSL が使われる | `brew install openssl@3` のうえ、**`OPENSSL_BIN=$(brew --prefix openssl@3)/bin/openssl` を明示**（版は 3.4+ か要確認） |

確認: `"${OPENSSL_BIN:-openssl}" version`（`OpenSSL 3.4.0` 以上）。未満で `cargo run` / `cargo test` すると、見つかった版と要件を示して止まる（テストは skip せず失敗理由を出して落ちる）。world-server の `MtlsIssuer` も同じフラグを使う（こちらは Docker イメージの `openssl` に依存し、本ゲートの対象外）。

## 前提: ビルド

Rust stable と **C コンパイラ**（依存の `ring` が C をビルドする。Linux は `build-essential`、Windows は VS Build Tools の C++）が要る。cmake・`libasound2-dev` は不要（`client/` の音声クレート向け。ルート [README](../README.md) の前提表を参照）。

## 環境変数

| 変数 | 既定 | 意味 |
|:---|:---|:---|
| `RELAY_AGENT_LISTEN` | `127.0.0.1:7450` | bind（**loopback 必須**） |
| `WORLD_JWKS_URL` | `http://127.0.0.1:4003/.well-known/jwks.json` | world JWKS |
| `RELAY_ID` | `alchemy-official` | Allocation Token `relay_id` 一致 |
| `RELAY_AGENT_WT_ENDPOINT` / `WT_ENDPOINT` | `https://gateway.example/wt` | WT ticket `aud` 照合先（Gateway URI） |
| `RELAY_TLS_DIR` | `/etc/alchemy/tls` | `client-ca-cert.pem` / `client-ca-key.pem` |
| `RELAY_AGENT_WORK_DIR` | `/tmp/alchemy-relay-agent` | 一時 CSR / 署名作業 |
| `OPENSSL_BIN` | `openssl` | openssl パス（**OpenSSL 3.4+ 必須**。`x509 -not_before` / `-not_after` が 3.4 で入った） |
| `RELAY_ALLOCATE_SHORT_WINDOW_SECS` | `10` | sub/IP 短窓 |
| `RELAY_ALLOCATE_LONG_WINDOW_SECS` | `60` | sub/IP 長窓 |
| `RELAY_ALLOCATE_SUB_SHORT_LIMIT` | `3` | 短窓あたり sub 上限 |
| `RELAY_ALLOCATE_SUB_LONG_LIMIT` | `10` | 長窓あたり sub 上限 |
| `RELAY_ALLOCATE_IP_SHORT_LIMIT` | `8` | 短窓あたり IP 上限 |
| `RELAY_ALLOCATE_IP_LONG_LIMIT` | `30` | 長窓あたり IP 上限 |
| `RELAY_AGENT_METRICS_ADDR` / `RELAY_AGENT_METRICS=1` | off / `127.0.0.1:9106` | loopback Prometheus |

## 起動

```bash
# 証明書: relay-server/scripts/gen-wan-dev-certs.sh …（client-ca-* を含む）
cargo run --release
curl -fsS http://127.0.0.1:7450/health
```

host / client: `RELAY_ALLOCATE_URL=http://127.0.0.1:7450`（Zenoh open 前に allocate）。world が `mtls` を返した接続は allocate しない。公網から Agent に届ける場合は SSH/Tunnel 等で **loopback に届ける**（`0.0.0.0` cleartext は起動しない）。

Web Gateway（x0158 以降）は **`POST /v1/wt/allocate`** のみを使う（Allocation allocate を Web の抜け穴にしない）。

## Docker（x0168）

リポジトリルートを build context に:

```bash
docker build -f relay-agent/Dockerfile -t alchemy-relay-agent:local .
```

Compose 拠点は [`docker-compose.e2e.relay-site.yml`](../docker-compose.e2e.relay-site.yml)（`network_mode: service:wt-gateway` で loopback allocate を維持）。

## CI

```bash
make ci-relay
# または ./.scripts/ci.sh relay
```
