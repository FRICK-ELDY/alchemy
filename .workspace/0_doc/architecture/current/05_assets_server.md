# L3 — `assets-server/`

[← auth-server](04_auth_server.md) · [次: world-server →](06_world_server.md)

```
assets-server/
├── lib/assets/        # CAS / VCS / Quota / Quarantine / Drive …
├── lib/assets_web/    # HTTP
├── config/
└── priv/
```

---

## `lib` 二層と外部

```mermaid
flowchart TB
    classDef web fill:#1d3557,stroke:#a8dadc,color:#fff
    classDef dom fill:#2d6a4f,stroke:#b7e4c7,color:#fff
    classDef ext fill:#b7410e,stroke:#ffd8a8,color:#fff

    subgraph web["assets_web/"]
        router["router.ex"]:::web
        ctrl["controllers/"]:::web
        plugs["plugs/AuthenticateUser · AuthenticateBlobRead · RateLimit"]:::web
    end

    subgraph dom["assets/"]
        blobs["blobs/（cas · grant · ref · public_read）· cas/"]:::dom
        drive["drive/"]:::dom
        profile["profile/（equipped_avatar · s-1155）"]:::dom
        vcs["vcs/ · vcs_object/"]:::dom
        quota["quota/"]:::dom
        q["quarantine/"]:::dom
        spawn["spawn_ticket/"]:::dom
        auth["auth/ · world/（jwks · federated_worlds）· place_hash_cache"]:::dom
        httpMod["http/bounded_get（受信上限・#1139）"]:::dom
        blake["blake3/"]:::dom
    end

    protoBins["protocol bins<br/>blake3-hash · vcs-object"]:::ext
    authSrv["auth-server JWKS"]
    worldSrv["world-server / 連合 World JWKS"]

    router --> ctrl --> plugs --> dom
    blake --> protoBins
    vcs --> protoBins
    auth -->|"User JWT"| authSrv
    auth -->|"PlaceRead / place_hashes"| httpMod --> worldSrv
```

---

## HTTP（`assets_web/router.ex`）

```mermaid
flowchart LR
    blobGet["GET /api/v1/blobs/:blake3（s-1116）"]
    blobsW["POST /api/v1/blobs<br/>POST /inventory/blobs"]
    driveR["GET /drive/nodes<br/>POST take_out / put_back"]
    quotaR["GET /quota"]
    ticketR["POST /spawn_tickets"]
    profileR["GET/PUT/DELETE /profile/equipped_avatar（RL・s-1155）"]
    vcsR["POST /drive/nodes/:node_id/promote_vcs<br/>POST /vcs/repos/:id/negotiate|push"]
    opPub["GET /api/v1/operator（認証不要・IP RL・s-966）"]
    well["/health · /ready · jwks"]

    blobGet --> blobAuth["plugs/AuthenticateBlobRead"]
    blobsW & driveR & quotaR & ticketR & profileR & vcsR --> userAuth["plugs/AuthenticateUser"]
```

| コントローラ | ドメインフォルダ |
|:---|:---|
| `blob_controller` | `blobs/` + `cas/` + `quarantine/` + `quota/` |
| `drive_controller` | `drive/` |
| `profile_controller` | `profile/`（`GET/PUT/DELETE /api/v1/profile/equipped_avatar`・IP×`sub` RL・s-1155） |
| `quota_controller` | `quota/` |
| `spawn_ticket_controller` | `spawn_ticket/` |
| `vcs_controller` | `vcs/` + `vcs_object/` |
| `operator_controller` | `operator.ex`（認証不要 `GET /api/v1/operator`・IP レート制限・s-966） |

---

## ドメイン深掘り（`assets/`）

```mermaid
flowchart TB
    subgraph writePath["書込ゲート"]
        q["quarantine/<br/>Worker Behaviour<br/>HeaderCheck / Noop"]
        quota["quota/<br/>Ledger · Reservation · Reaper"]
        pushGate["vcs/push_gate.ex"]
    end

    subgraph store["永続・CAS"]
        cas["cas/<br/>Backend · Local · S3"]
        blobs["blobs/<br/>CasObject · Grant · Ref"]
        vcs["vcs/<br/>Repo · Commit · Ref<br/>cert.ex（facade）+ cert/（issuance · verify · signing_key）<br/>push.ex（facade）+ push/（validation · writer）"]
        drive["drive/node.ex · prefab/"]
        profile["profile/equipped_avatar.ex（s-1155）"]
    end

    subgraph tickets["権利トークン"]
        spawn["spawn_ticket/<br/>assets 署名 JWT"]
        keys["spawn_ticket/keys.ex"]
    end

    subgraph ports["Port ワーカ"]
        blake["blake3/worker.ex"]
        vcsObj["vcs_object/worker.ex"]
    end

    q --> blobs
    quota --> blobs & vcs
    pushGate --> vcs
    blobs --> cas
    drive --> blobs
    vcs --> cas & blake & vcsObj
    profile --> drive & spawn
    spawn --> keys
```

**置いてあるもの**: ヘッダ検疫 Behaviour・CAS・Spatial VCS・SpawnTicket。  
**置いていないもの**（ライセンス境界）: pgvector / 知覚ハッシュ閾値（別リポ Proprietary）。

**s-1116（外部読取の所有権境界）**:
- `GET /api/v1/blobs/:blake3` は `AssetsWeb.Plugs.AuthenticateBlobRead` を経由する。`Authorization` ヘッダが存在する場合は既存 `AuthenticateUser` を厳格実行（不正 Bearer は即 `401` で外部経路へフォールバックしない）。`Authorization` 非送信時は `Blobs.fetch_federated/2` が最小読取境界のみを評価する:
  1. 明示公開 blob: `Assets.Blobs.PublicRead`（`:public_read_blake3s`・既定 `[]`・`cas_objects` へ `access` 列を追加しない）に明示登録された `blake3` は `X-Alchemy-Place-Read` の有無・発行元に関わらずローカルバイト直返し（`200`；`:s3` バックエンド時は 302 非発行で `403 forbidden`）。
  2. 非公開 blob + `X-Alchemy-Place-Read` 付き要求: `Assets.World.FederatedWorlds`（運営者明示登録台帳・既定 `[]`・HTTPS＋公開 DNS 検証・`redirect: false`・`Assets.Http.BoundedGet` によるストリーミング受信サイズ上限 `into:` 適用・#1139）で外部 World の `iss` と JWKS を検証し、`Assets.PlaceHashCache.resolve_federated/4`（issuer 分離キー・`redirect: false`・`Assets.Http.BoundedGet` ストリーミング受信上限適用）でシーン含有を確認した場合のみローカルバイト直返し（`200 application/octet-stream` + `nosniff`、302 非発行；`:s3` バックエンド時は外部リダイレクトを発行せず `403 forbidden`）。未登録 World や自拠点 issuer は `401`、シーン外 `blake3` は `403` で fail-closed 拒否。
  3. 非公開 blob + `X-Alchemy-Place-Read` なし要求: `401 missing_auth_token`。

**s-1203（Origin Cert 署名鍵の起動時読み込み）**:
- `config/runtime.exs` が `ORIGIN_CERT_PRIVATE_KEY_PATH`（本番は絶対パス必須）・`ORIGIN_CERT_KID`・`ORIGIN_CERT_GENERATE_KEY`（本番の既定は無効）を読み、`Assets.Application.start/2` が子プロセスの起動前に `Assets.Vcs.Cert.load_signing_key!/0`（`vcs/cert/signing_key.ex`）を呼ぶ。PKCS#8 Ed25519 PEM の秘密鍵から公開鍵を導出し、`:cert_signing_priv_key` / `:cert_signing_pub_key` を設定する。鍵が未設定・不正、または `kid` が不正なら起動を止める。

**s-1155（アカウント単位の着用アバター永続化）**:
- `Assets.Profile`（`Assets.Profile.EquippedAvatar`、`GET/PUT/DELETE /api/v1/profile/equipped_avatar`、`:user_auth` + `:rate_limited`）がアカウント単位の現在着用アバター DriveNode ポインタを永続化する。`PUT` 時は `Assets.Drive` 経由で対象 DriveNode の存在・所有者一致・全参照 `blake3` の `BlobGrant` 所持（`Assets.Prefab.Payload.Subtree` 参照抽出含む）および有効な `AvatarRoot`（`46`）Prefab を fail-closed 検証し、`GET` 時も同一条件を再検証（削除・Grant 失効・破損時は `{:ok, nil}` へ fail-closed；`room_id` 指定時は有効 `room_id` 検証のうえ `Assets.SpawnTicket` で全参照 `blake3` をカバーする短命 `SpawnTicket` を同時発行）、`DELETE` は冪等に既定アバターへ戻す。
