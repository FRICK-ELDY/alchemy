# Alchemy メモ — Web Guest：WebTransport 輸送と認証トークン設計（たたき台）

* **種別**: `memo/` 設計たたき台（**正本ではない**）。複数 AI / 人間レビュー用。採択後に [`../web_surface_plan.md`](../web_surface_plan.md) §4・ADR・スライスへ落とし込む
* **日付**: 2026-12-12（改訂 2026-12-13 朝・連合再判定）
* **状態**: 方針ドラフト（実装スライス **x0155–x015e** は `done` — 進捗正本は各 slices / [web-guest-slice-plan.md](web-guest-slice-plan.md)）。連合前提で案 A′／protocol 正本／DAG を再固定
* **関連**:
  * [`web-guest-slice-plan.md`](web-guest-slice-plan.md)（実装分割の正）
  * [`../web_surface_plan.md`](../web_surface_plan.md)（Web Surface 構想・W0〜W4）
  * [`../../0_doc/architecture/trust-boundary.md`](../../0_doc/architecture/trust-boundary.md)
  * [`../../0_doc/architecture/relay-server.md`](../../0_doc/architecture/relay-server.md) · [`../../0_doc/architecture/current/08_relay.md`](../../0_doc/architecture/current/08_relay.md)
  * [`../../0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md)（Step 3: Wasm + WebGPU + WebXR・Open Zenoh Relay）
  * [`../spatial_interest.md`](../spatial_interest.md)（Moore cell / Interest — Web も踏襲）
  * [`co-creation-platform-hardening-plan.md`](co-creation-platform-hardening-plan.md) S21
  * auth / world / relay-agent（mTLS **NotAfter ≈ 300s**）
* **優先価値**: **お客さまを守ること**（利便・実装速度より隔離・資格の最小化）。分散連合の土台を構造で妥協しない
* **目的**: ブラウザ Guest が「理論上つながる」輸送・認証の線引きを固定し、レビューで穴を潰す

---

## 0. レビュアへの読み方

本文は **採用方針 → 図 → トークン表 → Gateway 隔離 → 却下案 → 未決** の順。  
「実装手順書」ではない。

| 記号 | 意味 |
|:---|:---|
| **採用** | このたたき台の正とする |
| **将来** | 製品要件が立ってから。初期 Web ではやらない |
| **却下** | お客さま保護または信頼境界上、採らない |
| **後続必須** | 契約・claim は今固定。実装は公開／長時間の前まで |

---

## 1. 一行の方針

> **Web は Guest 専用クライアントとする**（ログインして部屋に参加できる。ブラウザが空間 Host にはならない）。  
> HTTPS で auth / world / assets（現行門番）。バスは **world 発行の短命 WT ticket**（`aud` = 当該 Gateway URI、`renewable_until` 付き）で **強信頼 WebTransport Gateway** に入る。  
> 認証の**既定**は **1-RTT（制御 Stream で ticket）**。`CONNECT` headers は任意の短縮。  
> Gateway は ciphertext 中継のみ。allocate は **CSR + WT ticket を relay-agent が検証**してから署名（**案 A′**）。特権は「有効 ticket 1 枚分」に閉じる。  
> アプリ層の機密は **wasm 内**。Host は **強い PC のネイティブ `host-server`**。S0（refresh なし）。

---

## 2. 採用決定一覧

| ID | 決定 | 内容 |
|:---|:---|:---|
| **D1** | 役割 | Web = **Guest のみ**（ログイン可・バス role=`guest`）。ブラウザ内 Host は初期スコープ外 |
| **D2** | 物理 Host | **現状 NO**。強い PC 上のネイティブ `host-server` |
| **D3** | バス輸送 | ブラウザ ↛ zenohd 直結。**WebTransport → Gateway → mTLS → zenohd** |
| **D3b** | Gateway 運用 | **当面**: 公式／ワールド運営者の **強信頼 Gateway のみ**。**将来**: 第三者オープンリレーは別フェーズ・別トークン |
| **D3c** | Web オリジン | **当面**: 公式 Origin 許可リスト。連合 per-operator は後続で拡張 |
| **D3d** | 配備 | Gateway は **zenohd と同居**（同一ホスト／同一ラック・loopback）。**CDN エッジに置かない** |
| **D4** | WT ticket | **案 A′**: world 発行。**`aud` = Gateway URI**（`wt_endpoint` と一致）。Browser の一致確認は設定ドリフト検出（攻撃防御の主ではない） |
| **D4b** | 握手 | **正（既定）= 1-RTT**: 制御 Stream で ticket（認証完了まで allocate/zenohd 非接続・サイズ/締切・他 Stream/Datagram 破棄）。**最適化**: `headers` 対応時は CONNECT に Bearer を載せ 1 RTT 短縮。分岐は `protocols` 交渉（try/catch 禁止）。Cookie で WT 認証する道は**将来も無い** |
| **D4c** | allocate | Gateway は CSR と **WT ticket を同梱**して **relay-agent** へ。agent が world JWKS で ticket を検証し `room_id` / `wire_cap` / `role` / `aud` を確認してから **拠点 CA** で署名（**案 A′**）。role CN は WAN ACL 互換の **`alchemy-guest`**；`sub`（および可能な限り `spk_hash`）は Subject `UID` / `serialNumber` と応答・監査へ（x0157）。**Web の署名実行点は agent**（world へ寄せない — §10） |
| **D4d** | 権威の分離 | **部屋の権威** = world（ticket / Room Token / `room_key` / JWKS）。**輸送の門番** = 当該 zenohd 拠点の relay-agent（拠点 CA）。同一運営ショートカットの world 直接 mTLS（x0066）は native 互換として残してよいが、**Web／連合の一般形は証明→拠点 CA** |
| **D5** | Remember Me | **S0 正**。**S1** 将来。**S2** 却下。リース更新（D12）と混同しない |
| **D6** | Gateway 隔離 | **1 WT = 1 ticket 束縛 = 1 guest mTLS = 1 `allowed_prefix`** |
| **D7** | prefix | **P2**: `alchemy/dev/room/{room_id}/{wire_cap}/` |
| **D8** | 二重タブ | **fail-closed**: 同一 `(sub, room_id)` 同時 **最大 2**。**3 本目は拒否**（`session_conflict`）。死んだ接続は **ハートビート欠落**で掃除。クライアントは **`navigator.locks`** で先に二重起動を防ぐ。任意: 同一 `sub`+`spk_hash` のみ自己置換を許す |
| **D9** | Gateway に渡さない | User access JWT · Room Token · `room_key` · session 秘密鍵 · refresh |
| **D10** | 段階 | 本メモは W3 相当。W1 オフラインと並行可 |
| **D11** | メッセージ規則 | 下記 §5.1。**署名済みフレームは分割しない**。`control` は **専用 Stream**（`edit` と相乗り禁止） |
| **D12** | セッション寿命 | ticket に **`renewable_until`**（例: 発行+8h）。バス継続は access TTL と**独立**に `session_sk` PoP で制御 Stream から更新。**実装は公開／長時間の前に必須**（最初の PR には入れなくてよい）。現行 mTLS TTL は **≈300s** |
| **D13** | 購読範囲 | Gateway 独自 AoI エンジンは作らない。**ネイティブと同じ Spatial Interest／Moore 購読**を踏襲。gap → **既存 Zenoh `…/snapshot` queryable**（assets に載せない） |
| **D14** | host 交代 | Gateway は **host generation 変化で WT を切らない**（部屋の出来事であり接続の出来事ではない） |
| **D15** | 公開入口 | **CSP / Trusted Types**（および適切な COOP/COEP）は **W3 を公に出す入口条件**。Echo 実証には必須ではない。**配信主体（x0167）**: `world-server` Phoenix（`WEB_GUEST_STATIC_DIR`）。Caddy は必須ではない |
| **D16** | UDP | UDP/443 非疎通では Web Guest は接続できないと**明記**し診断 UI。半端な WS フォールバックは初期に作らない |
| **D17** | 版交渉 | `protocols` で protocol pin／認証モードを交渉。不一致は close + 再読込案内 |
| **D18** | Kick | Web は Gateway マップから **即時 `close` 可能**。**公開前に実装必須**（ネイティブ TTL 待ちより早く蹴れる）。出荷順は **Kick → リース → CSP**（[web-guest-slice-plan.md](web-guest-slice-plan.md)） |
| **D19** | ワイヤ正本 | WT ticket claim・制御フレーム・D11 kind・`protocols`・close code の**定義とテストベクタは `protocol/`**。Gateway／wasm／agent はそれを参照。新規 kind・claim は protocol 先行。Web 専用方言禁止 |
| **D20** | SpaceTransport | `client-core` は protocol 定義の**実行 API**。native `client/app` の Zenoh 直叩き全面切替は本鎖必須ではないが、バス向け新規メッセージを app 私有形式で増やさない |

---

## 3. 保証すること / 保証しないこと

| 保証する | 保証しない |
|:---|:---|
| zenohd は JWT 非解釈（第1壁は mTLS + ACL） | `wire_cap` の秘匿 |
| 平文機密は Room AEAD + アプリ署名（wasm） | Gateway 侵害時のメタデータ・タイミング・偽 ciphertext 注入・DoS |
| ticket 検証前に Zenoh／無検証 allocate を開かない | XSS による RAM 秘密の窃取（CSP は公開入口で縮める） |
| allocate 特権は **提示された有効 WT ticket の範囲**に限定（案 A′・拠点 CA） | UDP 遮断環境での接続 |
| 部屋権威（world）と輸送 CA（relay 拠点）の分離が Web 経路で崩れない（D4d） | オープンリレー運用・課金・S2S JWKS 連合の本実装を本メモでやり切ること |
| ticket／framing／kind の単一正本が `protocol/` にある（D19） | native SpaceTransport 全面切替の同時完了 |
| テナント間で P2 prefix 外バイトを混ぜない | Remember Me（S1 まで） |
| 3 本目接続の置換悪用で正規ユーザーを恒久ロックアウトしない（fail-closed） | 発行済み mTLS の瞬時 revoke（**公開前は D18 で Web のみ強化**） |
| host generation 変化だけで Web だけ切断しない（D14） | WebXR・wasm サイズ等（別トラック） |

---

## 4. 構成（俯瞰）

```mermaid
flowchart TB
  subgraph browser["Browser — Guest Web Client"]
    Wasm["wasm + SpaceTransport"]
    Ram["RAM: access · Room Token · room_key · session · WT ticket"]
    Wasm --> Ram
  end

  subgraph httpsEdge["HTTPS"]
    Auth["auth-server"]
    World["world-server"]
    Assets["assets-server<br/>メッシュ等 CAS のみ"]
  end

  subgraph colocated["同居ホスト — 強信頼"]
    G["WT Gateway<br/>1-RTT ticket · prefix · 有界 T1"]
    Agent["relay-agent<br/>CSR+ticket 検証→署名"]
    Z["zenohd"]
  end

  Host["ネイティブ host-server"]

  Wasm -->|"S0 login"| Auth
  Wasm -->|"/tokens + session_pub"| World
  World -->|"Room Token · room_key · WT ticket"| Wasm
  Wasm -->|"WT 1-RTT ticket"| G
  G -->|"CSR + WT ticket"| Agent
  G <-->|"mTLS guest"| Z
  Wasm <-->|"Stream/Datagram AEAD"| G
  Z <--> Host
  Wasm -->|"blob GET"| Assets
  Wasm -.->|"gap→snapshot は Zenoh<br/>（assets ではない）"| G
```

---

## 5. 入室シーケンス（案 A′ + S0）

```mermaid
sequenceDiagram
  autonumber
  participant B as Browser wasm
  participant A as auth-server
  participant W as world-server
  participant G as WT Gateway
  participant R as relay-agent
  participant Z as zenohd
  participant H as host-server

  B->>A: POST /login（S0）
  A-->>B: access_token
  B->>B: session_sk 生成
  B->>W: POST /tokens + cnf.spk
  W-->>B: Room Token · room_key · WT ticket<br/>（aud·renewable_until·spk_hash 等）

  B->>G: WebTransport CONNECT<br/>（任意: Authorization ヘッダ最適化）
  B->>G: 制御 Stream 0: ticket（既定 1-RTT）
  Note over G: 認証完了まで allocate/Zenoh 禁止<br/>他 Stream/Datagram 破棄 · 締切
  G->>G: Origin · aud · prefix · T1 fail-closed
  G->>R: allocate(CSR + WT ticket)
  R->>R: JWKS で ticket 検証
  R-->>G: guest cert（≈300s）
  G->>Z: mTLS

  B->>G: control 専用 Stream / edit Stream / Datagram
  G->>Z: prefix 内のみ中継
  Z->>H: Intent 等
  H->>Z: frame/cell · snapshot queryable
  Z->>G: sample
  G->>B: 規則どおり Stream/Datagram
```

**Cookie**: CONNECT に自動添付されない。S1 の HttpOnly Cookie で WT を認証する道は**存在しない**（保証しない表に同じ）。

**1-RTT 既定の仕様骨子（D4b）**

* 最初の client-initiated bidirectional stream で ticket
* フレーム: `kind` + 長さ + ticket（上限例: 4 KiB）
* CONNECT 後締切（例: 2 秒）。超過・失敗は close code
* 認証完了まで他 Stream / Datagram は処理もバッファもしない
* `protocols` で版・`alchemy-auth-hdr` 有無を交渉

---

## 5.1 `SpaceTransport` メッセージ規則（D11）

| kind | 運び方 | 規則 |
|:---|:---|:---|
| `control`（認証・リース更新・HB・leave・版） | **専用 Reliable Stream** | `edit` / 大きな再同期と **相乗り禁止**（HoL 回避） |
| `edit` | Reliable Stream（control とは別） | |
| 署名済み `frame_delta` | **分割しない**。`≤ maxDatagramSize` なら **1 Datagram**。超過なら **1 frame = 1 unidirectional Stream** | `maxDatagramSize` は経路交渉値（定数化禁止）。超過 write の黙殺に注意 |
| `audio` | Datagram（MTU 内） | 推奨: `congestionControl: 'low-latency'`、`allowPooling: false`、可能なら `sendOrder` で音声優先 |
| 再同期 | ネイティブと同じ **Zenoh `…/snapshot` queryable** を Gateway が中継 | **assets-server にライブ snapshot を載せない**（CAS／メッシュと混同しない） |

損失修復: Datagram 欠落は常態。**seq／gap 検出 → 制御または既存経路で snapshot 要求**（ネイティブ x0024 と同型）。Gateway 独自プロトコルを増やさない。

初期垂直スライスは Stream Echo のみでもよいが、**上記規則を正とし、全部を単一 Reliable に押し込む実装を採らない**。

---

## 6. トークンと置き場

| 資格 | 発行 | Web 置き場（S0） | 見える相手 | 備考 |
|:---|:---|:---|:---|:---|
| access JWT | auth | RAM | HTTPS Bearer | バス継続は D12 と独立 |
| refresh | — | **発行しない（S0）** | — | |
| Room Token | world | RAM | host bind 等。**Gateway 禁止** | |
| `room_key` | world | RAM | wasm のみ | |
| session_sk | browser | RAM | 署名・リース PoP | |
| **WT ticket** | world | RAM | Gateway／relay-agent（allocate 時） | `aud`·`renewable_until` 等 |
| guest mTLS | relay-agent | Gateway のみ | zenohd | ≈300s。リース更新でロールオーバー（実装は後続必須） |

### 6.1 WT ticket claim

| claim | 必須 | 意味 |
|:---|:---|:---|
| `aud` | yes | 当該 Gateway URI |
| `sub` | yes | ユーザー id |
| `room_id` | yes | 部屋 |
| `wire_cap` | yes | P2 |
| `role` | yes | 当面 `guest` のみ |
| `jti` | yes | 監査。単回厳格は CONNECT 再試行で詰みうる → **N 回または `sub`+`spk_hash` 束縛**を実装時に決める |
| `exp` | yes | 接続確立用の短命 |
| **`renewable_until`** | yes | バス継続の上限（例: 発行+8h）。**契約に今入れる**。更新実装は公開／長時間前 |
| `spk_hash` | 推奨 | `session_pub` のハッシュ。自己置換・将来 PoP／Channel Binding 用 |
| `alloc_jti` 等 | 任意 | 追跡 |

`/tokens` に `wt_endpoint` を含め、Browser は `aud` と照合（ドリフト検出）。

**Claim 共有ベクタ（x0155 / D19）:** [`protocol/testdata/wt_ticket/`](../../../protocol/testdata/wt_ticket/)（正当 / 欠落 claim / 偽 `aud` / 期限切れ）。Gateway・relay-agent はここを参照（クレート内コピー禁止）。

---

## 7. Gateway マルチテナント隔離

### 7.1 不変条件

1. 1 WT = 1 mTLS = 1 `allowed_prefix`（P2）  
2. prefix 外は拒否／破棄  
3. ticket 検証成功前に Zenoh／allocate を開かない  
4. allocate は **必ず WT ticket 同梱**（無 ticket の CSR 署名をしない）  
5. `role≠guest` 拒否  
6. WT close / Leave / Kick(D18) / リース拒否 → mTLS 破棄  
7. 秘密・payload をログに出さない  
8. `aud` == 自 URI。Origin 許可リスト（**濫用の摩擦であり認証の主ではない**。安全性の主は D3b）  
9. **有界 T1 fail-closed**: `(sub, room_id)` ≤ 2。3 本目は **拒否**  
10. **host generation 変化で WT を切らない**（D14）  
11. zenohd と **同居**（D3d）

### 7.2 二重タブ

* サーバ: 3 本目拒否 + HB 掃除  
* クライアント: `navigator.locks`（`alchemy-room-{roomId}`）  
* Intent 後勝ちは host 既存仕様  

### 7.3 却下した緩和・誤処方箋

| 案 | 理由 |
|:---|:---|
| 3 本目を最古切断で置き換え | 盗んだ access による **恒久ロックアウト** |
| snapshot を assets HTTPS へ | ライブ host 署名状態と CAS の混同。輻輳対策は Stream 化・優先度・既存 Zenoh snapshot |
| Gateway 独自 AoI エンジンを W3 必須 | 既存 Spatial Interest を踏襲（D13） |
| `aud` 固定文字列 | クロス Gateway リプレイ |
| 無 ticket allocate | 侵害 Gateway が任意部屋の cert を取得 |

---

## 8. Remember Me（S0 / S1 / S2）

| プロファイル | 位置づけ |
|:---|:---|
| **S0** | **採用（正）** |
| **S1** | 将来（製品要件）。WT 認証には使えない |
| **S2** | 却下 |

長時間滞在の本丸は **D12 リース更新**であり S1 ではない。

---

## 9. Web Host

**現状 NO**。最強の理由は **XSS で host 鍵が抜けると取り返しがつかない**こと（背景タブ throttle はその次）。overview の Worker Host は非採用の将来オプション。

---

## 10. 却下した代替案

| 案 | 却下理由 |
|:---|:---|
| 案 B（Allocation を Browser→Gateway） | XSS 面。案 A′ で allocate 特権を縮めれば案 B を採る理由は薄い |
| **Web allocate を world 署名に寄せる** | ネイティブ x0066 との見た目一致にはなるが、**部屋権威と拠点 CA を再結合**する。第三者オープンリレー（overview）の一般形と衝突し、後で agent 検証を作り直す二度手間。強度は A′ と同型にできるが**連合土台としては妥協** |
| Room Token を Gateway に渡す | Intent 資格の漏洩 |
| zenohd 直結 mTLS | ブラウザ非現実的 |
| 独自 WS JSON バス | 二重管理・HoL |
| Web 専用 framing を先に置き後で protocol へ移す | D19 崩壊・方言化 |
| 初期から Host | §9 |

**位置づけ（二重経路）:** native の world 直接 mTLS（x0066）は同一運営ショートカット。Allocation→agent と Web 案 A′ が**一般形（証明→拠点 CA）**。Web のために world へ逆流させない。

---

## 11. `web_surface_plan` との関係

| 段階 | 本メモ |
|:---|:---|
| W0–W2 | 前提／並行／対象外（W2 Worker は W3 本格化で必要になりうる — COOP/COEP は D15 と一体） |
| **W3** | 本メモ |
| W4 | WebXR（Safari 主戦場 → D4b の 1-RTT 既定が効く） |

---

## 12. 未決 / 後続必須

| 区分 | 項目 |
|:---|:---|
| 未決 | `jti` の N 回再利用規則の数値 |
| 未決 | `renewable_until` の具体時間・lease 間隔 |
| 固定（x0157） | CN は WAN ACL 互換で **`alchemy-guest` 固定**。`sub` は Subject `UID`、`spk_hash`（任意）は `serialNumber`。応答 JSON と監査ログ（`ticket_jti`）にも載せる |
| 固定（x0158 / x0159） | framing: `u16 BE kind` + `u32 BE payload_len` + bytes（`SPACE_FRAME_HEADER_BYTES` = 6）。正本 [`protocol/src/space_transport.rs`](../../../protocol/src/space_transport.rs) + [`testdata/space_transport/`](../../../protocol/testdata/space_transport/) |
| 未決 | access TTL 短縮を初期から入れるか |
| 未決 | 公式ホスト名の具体、assets CORS |
| 未決 | `maxDatagramSize` 実測分布 |
| **後続必須（実装）** | D12 リース更新（claim は済）。出荷順は Kick（D18）の後 |
| **後続必須（公開前）** | D18 Kick 即時、D15 CSP（順: Kick → リース → CSP） |
| **後続** | Channel Binding（exportKeyingMaterial）、Put `sub` ホワイトリスト、observer、UDP フォールバック、オープンリレー、連合 minting world↔Gateway 登録、native SpaceTransport 全面切替 |
| **将来不変条件（文書のみ）** | ticket を出す world と Gateway 運営者は明示的信頼関係。designate していない Gateway はその ticket を受けない |

---

## 13. 脅威シナリオ（更新後の期待）

| # | シナリオ | 防御 |
|:---|:---|:---|
| T1 | 偽 Gateway が Room Token 要求 | D9。正規ビルドは渡さない |
| T2 | 盗んだ WT ticket | 短命 + prefix + AEAD。後続 PoP で強化 |
| T3 | 部屋取り違え | P2 + 1:1 mTLS |
| T4 | XSS | S0 + 公開前 CSP（D15） |
| T5 | 接続枯渇 | ticket + T1 fail-closed +（後続）レート |
| T6 | sim put | guest のみ + ACL + prefix |
| T7 | kick 残留 | **x015c**（D18: world→Gateway `revoke` → `session_revoked`；ネイティブは TTL のまま） |
| T8 | 二重タブ | locks + fail-closed。host 後勝ち |
| T9 | 侵害 Gateway が任意 room の cert | **案 A′**（ticket 同梱検証） |

---

## 14. 実装スライス

細分割と依存は **[`web-guest-slice-plan.md`](web-guest-slice-plan.md)** を正とする。

| 波 | ID | 要約 |
|:---|:---|:---|
| A | [x0155](../slices/x0155-world-wt-ticket-issue.md) | world WT ticket + `renewable_until` + **protocol ベクタ** |
| A | [x0156](../slices/x0156-wt-gateway-auth-skeleton.md) · [x0157](../slices/x0157-relay-wt-ticket-allocate.md) | 1-RTT・T1 · **案 A′（agent）** |
| B | [x0158](../slices/x0158-wt-gateway-zenoh-echo.md) | zenohd Echo（同居・**protocol ハーネス**） |
| C | [x0159](../slices/x0159-web-space-transport-contract.md) · [x015a](../slices/x015a-web-guest-minimal-join.md) · [x015b](../slices/x015b-web-guest-session-bounds.md) | protocol 上の契約・**狭い**最小入室・二重タブ |
| D | [x015c](../slices/x015c-web-gateway-kick-revoke.md) → [x015d](../slices/x015d-web-guest-lease-renewal.md) → [x015e](../slices/x015e-web-guest-public-edge.md) | **Kick → リース → CSP**（出荷門・ID 順一致） |

---

## 15. 変更履歴

| 日付 | 内容 |
|:---|:---|
| 2026-12-12 | 初版 |
| 2026-12-13 | `aud` URI、Stream/Datagram、有界 T1（当時は最古置換）、自前 Gateway、1-RTT 許容、trust-boundary 追記 |
| 2026-12-13 夜 | Fugu 精査反映: **1-RTT を正**、T1 **fail-closed**、**renewable_until** 契約、D11 **非分割規則**、**案 A′**、同居・Interest 踏襲・snapshot≠assets・host gen 非切断・CSP/UDP/Kick/版交渉。最古置換と snapshot→assets を却下 |
| 2026-12-13 夜 | 実装分割: x0155–x0164 と [web-guest-slice-plan.md](web-guest-slice-plan.md) |
| 2026-12-13 朝 | 連合再判定: **Web allocate の world 寄せを却下**（D4d・§10）。**D19 protocol 正本**・D20 SpaceTransport。出荷順 Kick→リース。slice-plan と同期 |
| 2026-12-13 | スライス renumber: x0160–x0164 → **x015a–x015e**（Kick=x015c・リース=x015d で出荷順と ID 順を一致） |

---

## 16. 判断チェック表（累積確定）

| # | 項目 | 決定 |
|:---|:---|:---|
| 1 | 握手 | **1-RTT が正**。headers は最適化 |
| 3 | Gateway | 当面強信頼。将来オープンリレーは別 |
| 4 | `aud` | Gateway URI |
| 5 | Origin | 当面公式リスト |
| 7 | T1 | **≤2・3本目拒否**（最古置換は却下） |
| 10 | D11 | **非分割規則** + control 専用 Stream |
| 12 | リース | **claim に `renewable_until`**。実装は公開／長時間前（Kick の後） |
| A′ | allocate | **CSR+ticket を relay-agent が検証→拠点 CA 署名**（world 寄せ却下） |
| D4d | 権威 | 部屋=world／輸送 CA=拠点 agent |
| D19 | 正本 | ticket／framing／kind → **`protocol/`** |
| B | Interest / snapshot / 同居 / UDP / CSP / Kick / host gen | §2 D13–D18 のとおり |
| 15 | trust-boundary | Gateway＝準信頼＋**無 ticket allocate 禁止** |

---

← [`web-guest-slice-plan.md`](web-guest-slice-plan.md) · [`web_surface_plan.md`](../web_surface_plan.md) · [`trust-boundary.md`](../../0_doc/architecture/trust-boundary.md)
