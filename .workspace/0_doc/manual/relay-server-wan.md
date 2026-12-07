# relay-server WAN 手順（ConoHa / Ubuntu 22.04・24.04）

ConoHa VPS 上の **relay-server**（`zenohd`・**TLS+mTLS**・`7447`）を待受し、拠点 host と外 client が同じ `ROOM_ID` / `wire_cap` に入る。短命 client 証明書は **world-server が署名**する（[x0066](../../roadmap/slices/x0066-ephemeral-mtls-world-issue.md)）。

| | 役割 |
|:---|:---|
| **relay-server** | zenohd の設定・待受（空間同期の仲介）。client CA 証明書で mTLS を検証する |
| **world-server** | CSR を受け、私有 client CA で短命 mTLS 証明書を署名する（CN は role 由来） |
| **relay-agent** | 互換フォールバック。world が `mtls` を返さないときだけ Allocation Token から証明書を出す |

前提 Slice: [x001a HTTPS](../../roadmap/slices/x001a-https-edge-tunnel.md) · [x001b](../../roadmap/slices/x001b-zenoh-wan-conoha.md) · **TLS: [x0022](../../roadmap/slices/x0022-liveliness-wan-tls.md)** · **Relay Agent: [x004e](../../roadmap/slices/x004e-relay-agent-mvp.md)** · **world 短命 mTLS: [x0066](../../roadmap/slices/x0066-ephemeral-mtls-world-issue.md)**  
config: [`relay-server/config.wan.json5`](../../../relay-server/config.wan.json5)  
DNS / Let's Encrypt（サーバ証明書のドメイン化）: [`relay-server-dns.md`](relay-server-dns.md)

**推奨 WAN**: `ZENOH_CONNECT=tls/…` の host / client がオンメモリで CSR を作り、`POST /api/v1/rooms/:room_id/tokens` に `csr_pem` を付ける。world は **CSR の Subject を使わず**、role から CN（`alchemy-host` / `alchemy-guest`）で署名して `mtls` を返す。zenohd の `root_ca_certificate` は、その署名に使った **同一 client CA の証明書**で検証する。`RELAY_ALLOCATE_URL` は互換経路で、world が `mtls` を返したときは allocate しない。

想定スペック: **Ubuntu 22.04 または 24.04**、4Core / 4GB RAM（手順は両 LTS で同じ）。

## 二重の壁

1. **第1壁 — Zenoh ACL（CN）**: mTLS で `alchemy-host` / `alchemy-guest` を識別し、`default_permission: deny` のうえ **キー族 × メッセージ × flow（非対称）** を許可する（[`config.wan.json5`](../../../relay-server/config.wan.json5)）。Host→Guest は Guest の sim **`put` egress** + Host への **`declare_subscriber` egress**（interest）；Guest→Host 連続 Intent は Guest の `input` **`put` ingress** + Guest への **`declare_subscriber` egress**（host 購読 interest）。**sim への Guest `put` ingress は deny**（偽装 Publish / Fan-out 増幅を遮断）。WAN では `shared_memory` を切る。部屋の鍵空間を隠す壁ではない。詳細・WAN 検証は [x0067](../../roadmap/slices/x0067-zenohd-acl-put-family-host-guest.md)
2. **第2壁 — Room 鍵 AEAD**（[x0069](../../roadmap/slices/x0069-room-key-aead.md)）: Token の `room_key` で payload を暗号化。`wire_cap` はキー式ルーティング用であり、wildcard subscribe で**列挙されうる**（秘匿しない）

zenohd は **JWT を見ない**。平文 TCP は待受しない。`quic/` 待受は対象外。

## 構成

| 役割 | 配置 |
|:---|:---|
| auth / world / assets | 拠点（x001a Tunnel 可） |
| client CA 秘密鍵 | **拠点 world**（`MTLS_CA_KEY_PATH` または `MTLS_CA_KEY_PEM`） |
| client CA 証明書 | 拠点 world と **VPS zenohd**（`root_ca_certificate`）で同じファイル |
| host-server | 拠点。`ZENOH_CONNECT=tls/<VPS_HOST>:7447`（`tls/` なら CSR を自動で付ける） |
| 外 client | x001a の `https://…` + 同じ `ZENOH_CONNECT` |
| relay-server（zenohd） | **VPS**（mTLS + role ACL） |
| relay-agent | 任意。world に CA が無いときの互換（例 `:7450`） |

client の秘密鍵は配布物に同梱しない。接続のたびに手元で作り、一時 PEM に書く（Unix `0600` / Windows 現行ユーザー限定 DACL；置換・期限切れ掃除は [x0078](../../roadmap/slices/x0078-mtls-temp-acl-sweep.md)）。

---

## 初回セットアップ

手元（開発マシン）で材料を作り、**拠点 world** と **VPS** へ配る。生成もコピーも、まず手元で行う。

### 1. SSH と zenohd（VPS）

```bash
ssh ubuntu@<VPS_IP>
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
source "$HOME/.cargo/env"
cargo install zenohd
zenohd --help | head
# いったんログアウトして手元に戻る
```

### 2. 証明書を作る（手元）

スクリプトは **私有サーバ CA** と **client CA** を同じ鍵から複製する開発用。Let's Encrypt に移すときは **サーバ証明書だけ**差し替え、**client CA（`client-ca-*.pem`）は作り直さない**。再実行すると client CA も新規になり、既発行の短命 client 証明書と zenohd の検証が食い違う。

```bash
# 手元のリポジトリで
bash relay-server/scripts/gen-wan-dev-certs.sh <VPS_IP_or_DNS> ./alchemy-tls-wan
```

| ファイル | 置く場所 | 用途 |
|:---|:---|:---|
| `server-cert.pem` / `server-key.pem` | **A.** VPS `/etc/alchemy/tls/` | 私有サーバ証明書の listen |
| （LE fullchain / privkey） | **B.** VPS（certbot パスまたは `/etc/alchemy/tls/`） | 公開 DNS 名があるときの listen。手順は [`relay-server-dns.md`](relay-server-dns.md) |
| `client-ca-cert.pem` | VPS `/etc/alchemy/tls/` **と** 拠点 world | zenohd の `root_ca_certificate`。world の `MTLS_CA_CERT_PATH` |
| `client-ca-key.pem` | 拠点 world のみ（`0600`） | `MTLS_CA_KEY_PATH`。world が CSR に署名する |
| `ca-cert.pem` | **A** のとき host / client | `ZENOH_TLS_ROOT_CA`（zenohd サーバ証明書を信頼する）。**B** では不要 |

#### A. 開発用（私有サーバ証明書）— VPS へ

```bash
# 手元 → VPS（client CA の鍵は送らない）
scp ./alchemy-tls-wan/server-cert.pem ./alchemy-tls-wan/server-key.pem \
  ./alchemy-tls-wan/client-ca-cert.pem ubuntu@<VPS_IP>:/tmp/alchemy-tls/

ssh ubuntu@<VPS_IP>
sudo mkdir -p /etc/alchemy/tls
sudo cp /tmp/alchemy-tls/server-cert.pem /tmp/alchemy-tls/server-key.pem \
  /tmp/alchemy-tls/client-ca-cert.pem /etc/alchemy/tls/
sudo chmod 600 /etc/alchemy/tls/server-key.pem
rm -f /tmp/alchemy-tls/server-key.pem
```

#### B. 本番寄り（Let's Encrypt）— サーバ証明書だけ

1. 手元で §2 の gen を一度だけ実行し、**`client-ca-cert.pem` だけ** VPS へ置く（`server-*.pem` は LE に置き換えるので VPS の listen には使わない）
2. サーバ証明書の取得・config 差し替えは [`relay-server-dns.md`](relay-server-dns.md)
3. `enable_mtls` / `root_ca_certificate`（私有 client CA）/ ACL は残す

```bash
scp ./alchemy-tls-wan/client-ca-cert.pem ubuntu@<VPS_IP>:/tmp/alchemy-tls/
ssh ubuntu@<VPS_IP> 'sudo mkdir -p /etc/alchemy/tls && sudo cp /tmp/alchemy-tls/client-ca-cert.pem /etc/alchemy/tls/'
```

`client-ca-key.pem` は推奨経路では VPS に置かない。Relay Agent を併用するときだけ、後述の `RELAY_TLS_DIR` に証明書と鍵の両方を置く。

### 3. 拠点 world に署名 CA を渡す（手元 → 拠点）

証明書と秘密鍵の **両方**が必要。パス方式（`MTLS_CA_*_PATH`）か PEM 方式（`MTLS_CA_*_PEM`）のどちらか一方の **方式**を選ぶ。どちらの方式でも **cert と key のペア**を揃える（片方だけでは `resolve_ca` が失敗する）。

```bash
# 例: 拠点マシン上の固定パスへ（手元から scp / 共有ディレクトリなど）
mkdir -p /etc/alchemy/mtls
cp ./alchemy-tls-wan/client-ca-cert.pem ./alchemy-tls-wan/client-ca-key.pem /etc/alchemy/mtls/
chmod 644 /etc/alchemy/mtls/client-ca-cert.pem
chmod 600 /etc/alchemy/mtls/client-ca-key.pem
```

world の環境変数（秘密鍵をログやレスポンスに出さない）:

```bash
# パス方式（cert / key 両方）
MTLS_CA_CERT_PATH=/etc/alchemy/mtls/client-ca-cert.pem
MTLS_CA_KEY_PATH=/etc/alchemy/mtls/client-ca-key.pem

# または PEM 方式（cert / key 両方。PATH 方式と併用しない）
# MTLS_CA_CERT_PEM="$(cat /etc/alchemy/mtls/client-ca-cert.pem)"
# MTLS_CA_KEY_PEM="$(cat /etc/alchemy/mtls/client-ca-key.pem)"
```

署名は openssl CLI（Elixir に x509 パッケージは足さない）。`openssl` が PATH に無いときは `OPENSSL_BIN` で実行ファイルを指定する。署名の `-not_before` / `-not_after` は **OpenSSL 3.4+** のみ対応（Ubuntu 24.04 既定の 3.0 系や Git for Windows 同梱 3.2.3 は不可）。world には起動時の版ゲートが無い（warmup は CA 設定時に `openssl version` をログに出すだけ）。CA 設定済みで版が未満のとき、`csr_pem` 付きの `/tokens` は署名が `openssl_failed` になり fail-closed で 5xx を返す（`csr_pem` 無しの `/tokens` は影響を受けない）ので、Docker イメージの版をログで確認する。互換フォールバックの relay-agent は起動時に版を確認して未満なら停止する（[relay-agent/README.md](../../../relay-agent/README.md)）。未設定、または CA が読めないとき、world は `csr_pem` を無視して Token だけ返し、`mtls` フィールドは付けない。

**Docker prod**（`world-server/docker-compose.prod.yml`）: host の `world-server/priv/mtls/` をコンテナの **`/etc/alchemy/mtls:ro`** に bind する（`/var/lib/world` 配下は entrypoint の `chown` と `:ro` が衝突するため使わない）。`.env.prod` で `MTLS_CA_*_PATH=/etc/alchemy/mtls/…` をセットする。秘密鍵はコンテナ user `world` から読めること（`:ro` では entrypoint が直せない）。Room Token PEM / SQLite は引き続き named volume `world_prod_keys`（`/var/lib/world`）。

API 上の `expires_at` と openssl の **NotAfter はともに約 300 秒**（Room Token TTL と同値・[x0068](../../roadmap/slices/x0068-relay-mtls-ttl-bound-ci.md)）。これは本番 WAN 向けの短命契約である。

- **guest**: Token refresh で新しい CSR / PEM を入れたあと、`mtls_reopen_pending` により Desktop / XR が Zenoh を reopen する（連続プレイを 300s で落とさない）。
- **host**: mid-flight Zenoh reopen はまだしない。確立済み TLS は通常そのまま続き、クラッシュ再起動・再接続は refresh 済み PEM を使う。Token refresh を止めると再接続時に失敗し得る。

### 4. config 配置（VPS）

```bash
sudo mkdir -p /etc/alchemy
sudo cp relay-server/config.wan.json5 /etc/alchemy/zenoh-wan.json5
# listen: tls/0.0.0.0:7447
# A: listen_* → /etc/alchemy/tls/server-*.pem
# B: listen_* → Let's Encrypt fullchain/privkey（relay-server-dns.md）
# root_ca_certificate: /etc/alchemy/tls/client-ca-cert.pem（A/B 共通）
# enable_mtls: true と access_control はそのまま
```

### 5. systemd

`/etc/systemd/system/alchemy-zenohd.service` 例:

```ini
[Unit]
Description=Alchemy zenohd (WAN TLS)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/home/ubuntu/.cargo/bin/zenohd -c /etc/alchemy/zenoh-wan.json5
Restart=on-failure
RestartSec=3

[Install]
WantedBy=multi-user.target
```

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now alchemy-zenohd
sudo systemctl status alchemy-zenohd
```

### 6. ufw

7447 の入場は **mTLS**（client CA で署名された証明書が無い接続は zenohd が拒否する）。送信元 IP の固定リストは **推奨手順に含めない**（任意の追加硬化。下記）。

```bash
sudo ufw default deny incoming
sudo ufw default allow outgoing
sudo ufw allow OpenSSH
sudo ufw allow 7447/tcp
sudo ufw enable
sudo ufw status numbered
```

すでに「特定のグローバル IP だけ 7447」というルールがある VPS で、未知のクライアント回線からも入室したいときは、そのルールを外して `ufw allow 7447/tcp` にする。限定ルールが残っていると、登録外のクライアントは握手の前に捨てられる。

ベンダーのセキュリティグループも **7447/tcp をクライアントから到達できる**ようにする。SSH は送信元を絞ったままにする。平文の publish ポートは増やさない。

**任意の追加硬化**: 運用上、接続元グローバル IP が固定で分かる場合だけ、7447 を送信元制限してもよい。これは保証ではない。公網で開くと第1壁の **guest 購読面**（`frame` / `manifest` 等の subscribe）にも到達しうるので、部屋の**機密性**は第2壁（Room 鍵 AEAD・x0069）とアプリ署名に依存する。`wire_cap` はルーティング用であり秘匿しない。

到達確認:

```bash
nc -vz <VPS_IP> 7447
```

`bash .scripts/smoke-zenoh-wan.sh` は TCP 待受の確認であり、TLS 握手は見ない。

### 7. Relay Agent（任意・互換 / CSR-only）

world に `MTLS_CA_*` が無い既存構成向け。推奨経路（world が `mtls` を返す）では起動しない。

`POST /v1/allocate` は world と同じく **client CSR 必須・応答に秘密鍵無し**（P0-4）。`RELAY_AGENT_LISTEN` は **loopback のみ**（`0.0.0.0` 等の cleartext は起動拒否）。WAN の host / client から届けるときは SSH トンネルや sidecar で VPS の `127.0.0.1:7450` に寄せる。

**OpenSSL 3.4+ 必須**（`x509 -not_before` / `-not_after`）。Ubuntu 24.04 の VPS は既定が 3.0 系なので、3.4+ を別途入れて `OPENSSL_BIN` で指す。未満だと起動時に見つかった版と要件を示して停止する（[relay-agent/README.md](../../../relay-agent/README.md)）。

```bash
cd relay-agent
cargo build --release
# OPENSSL_BIN=/opt/openssl-3.4/bin/openssl   # 3.4+（既定の openssl が 3.4 未満のとき）
# WORLD_JWKS_URL=https://world…/.well-known/jwks.json
# RELAY_TLS_DIR=/etc/alchemy/tls   # client-ca-cert.pem と client-ca-key.pem
# RELAY_AGENT_LISTEN=127.0.0.1:7450
./target/release/alchemy-relay-agent
```

host / client に `RELAY_ALLOCATE_URL=http://127.0.0.1:7450`（またはトンネル先）を付ける。world が `mtls` を返した接続は、この URL が設定されていても allocate しない。

---

## クライアント起動

`ZENOH_CONNECT` が `tls/` で始まる（または `WORLD_MTLS=1`）とき、host / client は Room Token 要求に CSR を付ける。事前に client 証明書を配る手順は無い。

### 拠点 host

world / auth が同じマシンの既定（`:4003` / `:4002`）なら URL は省略できる。world に §3 の CA が入っていること。

```powershell
$env:ZENOH_CONNECT = "tls/<VPS_HOST>:7447"
# 私有サーバ証明書（§2-A）のときだけ:
# $env:ZENOH_TLS_ROOT_CA = "D:\path\to\ca-cert.pem"
cd D:\github\frick\alchemy\client
cargo run -p host-server
```

### 外 client（別ネットワーク）

```powershell
$env:AUTH_URL = "https://auth.example.tld"
$env:WORLD_URL = "https://world.example.tld"
$env:ASSETS_URL = "https://assets.example.tld"
$env:ZENOH_CONNECT = "tls/<VPS_HOST>:7447"
# 私有サーバ証明書（§2-A）のときだけ:
# $env:ZENOH_TLS_ROOT_CA = "D:\path\to\ca-cert.pem"
$env:ROOM_ID = "local"
$env:ALCHEMY_FORCE_DESKTOP = "1"
cd D:\github\frick\alchemy\client
cargo run -p client
```

2 台目も同じ `ROOM_ID` / `ZENOH_CONNECT` で起動。logout → Leave で即時 reclaim（x0019）。liveliness 偽 Delete は jti 不一致で無視（x0022）。

```bash
export ZENOH_CONNECT=tls/<VPS_HOST>:7447
# export ZENOH_TLS_ROOT_CA=/path/to/ca-cert.pem   # §2-A のとき
bash .scripts/smoke-zenoh-wan.sh
```

---

## 毎回の運用

1. 拠点 world が `MTLS_CA_CERT_PATH` と `MTLS_CA_KEY_PATH`（または PEM ペア）を読める  
2. VPS: `systemctl status alchemy-zenohd` が active  
3. 拠点: auth / world / assets（+ 必要なら cloudflared）  
4. 拠点: `ZENOH_CONNECT=tls/<VPS_HOST>:7447` で host-server  
5. 外: x001a URL + 同じ `ZENOH_CONNECT` で client  
6. client CA をローテするとき以外は `gen-wan-dev-certs.sh` を再実行しない  

---

## トラブルシュート

| 症状 | 見ること |
|:---|:---|
| TLS handshake 失敗 | サーバ証明書の CN/SAN と `ZENOH_CONNECT` のホスト名。§2-A なら `ZENOH_TLS_ROOT_CA`。client 証明書拒否なら、world の CA と zenohd の `root_ca_certificate` が同じ `client-ca-cert.pem` か、world が `mtls` を返しているか。gen を再実行して client CA だけ作り直していないか |
| Token は取れるが zenoh に入れない | world ログの `MTLS CA not configured` / `unreadable`。PATH/PEM で cert・key が揃っているか。`csr_pem` が無視されると `mtls` が無く、`RELAY_ALLOCATE_URL` も無ければ client 証明書が無い |
| connection refused | zenohd / `ss -lntp \| grep 7447`。ufw とセキュリティグループが 7447/tcp を許可しているか。平文 `tcp/` で繋いでいないか |
| 特定の回線だけ届かない | 送信元 IP 限定の 7447 ルールが残っていないか（推奨は `allow 7447/tcp`） |
| mTLS は通るが Manifest が届かない | (1) Guest sim の `put` **egress**（`guest-egress-sim`）(2) Host の `declare_subscriber` **egress**（`host-egress-declare`；**388b768 は put egress ありでもここ欠落で沈黙**）(3) `shared_memory: false`、host 起動維持。Intent がすぐ `reason=ttl` なら `guest-egress-interest` 欠落も疑う。音声（`…/audio/*`）が届かないときは `audio-peer`（host / guest 双方が policy に含むか）を確認。切り分け: `RUST_LOG=zenoh::net::routing::interceptor=trace`（[x0067](../../roadmap/slices/x0067-zenohd-acl-put-family-host-guest.md)） |
| HTTPS は通るが空間が空 | `ZENOH_CONNECT` / `ROOM_ID` の一致。機密性は Token の `room_key`（AEAD・第2壁）、到達は同じ `wire_cap` キー式 |

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| WAN 待受が TLS+mTLS（平文 TCP の公開をしない） | QUIC / WebTransport / P2P |
| world が CSR を受け、Subject を使わず role CN で短命 cert を署名する | 期限 30 分前の完全な自動セッション再 open |
| zenohd と world が同一 client CA を検証と署名に使う | ACL ホットリロード / per-room subject |
| role CN ACL（第1壁: キー族 × 非対称 put + **`declare_subscriber` egress**（`host-egress-declare` / `guest-egress-interest`）；guest sim は put egress のみ・put ingress deny；SHM off）と Room 鍵 AEAD（第2壁: 機密性・x0069） | 第1壁だけで部屋のキー空間を秘匿すること；`wire_cap` トピック名の秘匿；ACL ホットリロード / per-room subject |
| 音声キー族（x014d）: `audio-peer` ルールで host / guest 双方が `…/audio/*` のみ `put`・`declare_subscriber`（ingress/egress）。Storage なしの中継 | 音声のルーム間分離・帯域隔離・退室/キック判定；キー式セグメントの真正性；`tls/` TCP 上の低遅延 |
| ローカル `tcp/` と、CA 未設定時の Relay Agent 経路 | 送信元 IP allowlist（任意硬化。運用完了も非保証） |
| x001a HTTPS と併用した外からの入室 | 端末に置いた一時 PEM の窃取 |
| liveliness Delete が検証済み jti に紐付く（x0022） | client 秘密鍵の永続同梱；gen 再実行後の旧 client cert 互換 |
