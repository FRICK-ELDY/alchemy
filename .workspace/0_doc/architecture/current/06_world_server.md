# L3 — `world-server/`

[← assets-server](05_assets_server.md) · [次: protocol →](07_protocol.md)

```
world-server/
├── lib/world/         # 部屋・Token・Verifier・Zenoh・Seal・moderation・audit …
├── lib/world_web/     # HTTP
├── lib/mix/tasks/     # 運用タスク（通報の取得・クローズ、発行監査の参照）
├── config/
└── priv/
```

---

## `lib` 二層と外部接続

```mermaid
flowchart TB
    classDef web fill:#1d3557,stroke:#a8dadc,color:#fff
    classDef dom fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef guard fill:#1b4332,stroke:#74c69d,color:#fff

    subgraph web["world_web/"]
        router["router.ex"]:::web
        roomCtrl["controllers/room_*controller.ex<br/>（room · room_host · room_scene · room_place）"]:::web
        fedCtrl["controllers/federation*_controller.ex<br/>（exhibits · asset_authorities · export）"]:::web
        relCtrl["controllers/relation_controller.ex"]:::web
        vrCtrl["controllers/voice_report_controller.ex<br/>（本文は voice_report_body で認証後に読む）"]:::web
        opCtrl["controllers/operator_controller.ex"]:::web
        plugs["plugs/"]:::web
    end

    subgraph dom["world/"]
        rooms["rooms/"]:::dom
        token["token/ · allocation_token · mtls_issuer"]:::dom
        net["network/zenoh/ · relay/（selector · health_monitor）"]:::dom
        fed["federation/（ledger · exhibit_export · fetcher · cache）"]:::dom
        ver["verifier/"]:::guard
        seal["manifest_seal* · host_attestation"]:::dom
        auth["auth/ · assets/ · auth_access"]:::dom
        gates["tos_version · age_tier · content_rating · voice_routing"]:::guard
        modr["moderation/ · audit/"]:::dom
    end

    authSrv["auth-server"]
    assetsSrv["assets-server"]
    zenohd["relay-server"]
    protoBin["protocol/manifest-seal-hash"]
    intakeBin["protocol/voice-report-intake"]
    clipBackend["私有クリップストア<br/>Local / R2"]

    router --> roomCtrl & fedCtrl & relCtrl & vrCtrl & opCtrl --> plugs --> dom
    auth -->|"JWKS / access S2S"| authSrv
    auth -->|"SpawnTicket JWKS"| assetsSrv
    net --> zenohd
    seal --> protoBin
    modr --> intakeBin
    modr --> clipBackend
```

---

## HTTP（`world_web/router.ex`）

**s-1104 / s-1148**: `RoomSceneController.create_scene_save/2` と `World.Rooms.Scene.{Save,SavePatches.CreatedNode,SavePatches.Normalize,SavePatches.Apply,SavePatches.Duplicate,Storage}` が非 CAS 専用 `created_nodes`（`blake3 == ""` 強制）・後方互換スパース属性（`name` / `active` / `edit_scope_owner_sub`）・canonical 姿勢更新・揮発 Kind（`29`/`30`/`41`/`47` `AvatarWearer`）拒否・保存後孤児 `components[].owner_entity_id` 拒否を fail-closed 適用し、適用順 `despawns` → `spawns` → `created_nodes` → `duplicates` → `parents` → `fields` で packed CAS 永続化する。

**x0167**: `WorldWeb.Plugs.WebGuestStatic` — `WEB_GUEST_STATIC_DIR` が指す Guest `public/` を x015e 相当ヘッダで配信（公開入口の正本）。`/api`・`/health`・`/.well-known` 等は予約で静的に取られない。S0 のセッション秘密鍵はブラウザの RAM に留める。

**s-692**: 専用の Windows 開発 Compose に限り `WorldWeb.Plugs.DevGuestLogin` が同一 Origin の固定 `POST /api/v1/auth/login` を実 Auth へ中継する。`dev` 設定でのみ有効。通常の Auth 認証と World `/tokens` のアクセス判定を使い、CSP・CORS・本番ルートは緩和しない。

**s-1115（案内の連合・B→A 展示カタログ交換）**: `World.Federation`（`Ledger` / `Peer` / `Endpoint` / `ExhibitExport` / `ExhibitCache` / `Fetcher`）と `WorldWeb.Plugs.FederationS2S`・`FederationExportController`・`FederationController`・`mix world.federation.peer` を追加。
- 運営者手動登録の連合台帳 `federation_peers`（`operator_id`・承認済み `exhibit_endpoint` / `entry_endpoint`・独立フラグ `receive_exhibits` / `publish_exhibits` / `suspended`、既定すべて OFF）と部屋側 `allow_federated_exhibit`（既定 `false`、`PUT /api/v1/rooms/:room_id/federated_exhibit`）。非 `public` または非 `all_ages` の部屋は同意 ON でもエクスポート対象から fail-closed 除外する。
- B 側展示エクスポート `GET /api/v1/federation/export/exhibits` は専用 S2S 資格情報（`x-alchemy-federation-operator-id` / `x-alchemy-federation-token`、SHA-256 ハッシュ保管・定数時間比較・ログ非出力；既存 `/internal/*`・User Bearer 非流用）で保護し、最小 8 フィールド（`operator_id` / `operator_name` / `exhibit_id` / `title`［≤64文字サニタイズ］ / `entry_endpoint` / `content_rating="all_ages"` / `updated_at` / `expires_at`）のみ返す。
- A 側 `World.Federation.Fetcher` はバックグラウンド定期取得（既定 60 秒間隔・3 秒タイムアウト・`redirect: false`・展開後 64 KiB 上限・相手ごと最大 20 件・`entry_endpoint` 承認済みオリジン一致検証・TTL ≤ 5 分・失敗時指数バックオフ）で独立 ETS `:world_federation_exhibit_cache` に保持し（`rooms` 行へ混入しない）、`GET /api/v1/federation/exhibits`（User Bearer 認証必須）は ETS のみを読むため相手拠点ダウン中も通常 `GET /api/v1/rooms` を一切待たせない。A 側 `suspended` / `receive_exhibits=false` で一覧から即時非表示（台帳フィルタ。同一プロセス内の操作ではキャッシュもパージ）、B 側同意解除／`publish_exhibits=false` で 403/除外により次回取得または TTL 経過後に確実消去。
- `mix world.federation.peer` は `World.MixBoot`（`World.Repo` のみ起動）で動くため、稼働中の `world-server` と並行して実行できる。別プロセスなので稼働中サーバーの ETS はパージせず、停止の即時性は一覧取得時の台帳フィルタで保証する（TTL 内に `resume` すると残存キャッシュが再表示される）。トークンを含みうる台帳の insert / update は Ecto のクエリログから除外し、S2S トークンを SQL ログに出さない（Ecto telemetry イベントの params 秘匿は保証しない）。`Federation.Peer` の構造体と changeset の `inspect` にも `outbound_token` と `inbound_token_hash` を出さない（s-1188。changeset に渡す前の生の map は対象外）。
- **停止の維持（s-1186）**: 台帳の更新は、明示されていないフラグを変えない。`Ledger.upsert_peer/1` は停止中の相手への `suspended: false` を拒否し、解除は `resume` または `flags --suspended false` だけで行う。起動時の `WORLD_FEDERATION_PEERS_JSON` 投入は、既存の相手のフラグを止める方向（`suspended: true`、`receive_exhibits` / `publish_exhibits` / `allow_external_assets: false`）だけに反映し、緩める方向は無視する。どちらも `operator_id` とフラグ名を `warning` で出す。表示名・URL・`asset_authority`・トークンは更新し、新規の相手には設定値をそのまま使う。設定に不正な値が混在して投入をスキップする場合も、既存の相手には有効な止める方向のフラグだけを反映する。投入は `Fetcher` の起動時に走るため、サーバー起動のほか、`Fetcher` が異常終了して再起動したときにも行われる。設定に止める方向の指定が残っている相手は CLI で再開しても次の投入で再び止まり、`delete` した相手も設定に残っていれば新規として登録される。
- **取得失敗の把握と復帰（s-1187）**: `Fetcher` は定期取得の失敗を `Federation.FetchBackoff` に記録し、相手ごとに失敗の開始・理由の変化・待ち時間の延長を `warning`（`operator_id` / `reason` / `failures` / `next_attempt_in_s`）、復旧を `info` で出す。待ち時間が上限（10 分）に達したあとの同じ理由の失敗は出さない。`reason` は `remote_revoked:403`・`http_status:503`・`transport_error:timeout`・`missing_outbound_token` のような分類名だけで、トークン・ヘッダー・応答本文は含めない。前回の試行後に台帳の行（`updated_at` を含む全項目）が変わっていれば、待ち時間を無視して次の定期取得で再取得し、連続失敗回数を数え直す。B 側だけが復旧した場合は A 側で台帳が変わらないため最大 10 分待つ。すぐに再取得させるには、A 側で `mix world.federation.peer suspend` のあとに `resume` を実行する。同じ内容の `upsert` や、停止していない相手への `resume` では再取得しない。

**s-1116（外部 Assets authority 許可リスト配布）**: `federation_peers` に `asset_authority`（nullable）・`allow_external_assets`（既定 `false`）と `World.Federation.AssetAuthority` を追加し、認証済み `GET /api/v1/federation/asset-authorities`（`FederationController.asset_authorities/2`、既定 `[]`、未認証 `GET /api/v1/operator` の 4 フィールド契約は非変更）で承認済み（`allow_external_assets == true` ∧ `suspended == false`）の正規化済み公開 DNS authority（`scheme: "https"`）のみを配布する。私設網・IP リテラル・ポート・単一ラベル・予約 TLD（`.local` / `.localhost` / `.internal` / `.lan` / `.home` / `.arpa` 等）は登録時・配布時の双方で fail-closed 拒否する。

**s-1118（マルチリレー選択・死活フェイルオーバー）**: `World.Relay`（ファサード）＋ `World.Relay.{Node,Selector,HealthProbe,HealthMonitor}` を追加。運営者手動設定の複数リレー拠点（`WORLD_RELAYS_JSON` または単一リレー環境変数 `DEFAULT_RELAY_ID` / `RELAY_ALLOCATE_URL` / `RELAY_CONNECT_URL` 後方互換）をバックグラウンド `/health` 監視（タイムアウト 2 秒・リダイレクト禁止・4 KiB 上限・失敗時指数バックオフ・`429` + `Retry-After` 過負荷退避と回復時自動復帰）して ETS `:world_relay_health` に保持し、`RoomTokenIssuer` がロックフリーで健全リレーを選出して Allocation Token の `relay_id` クレームおよびレスポンスの `relay_id` / `relay_allocate_url` / `relay_connect_url` へ反映する。全リレー不可時は fail-closed（`503 relay_unavailable`）で鍵・トークンを返さない。

```mermaid
flowchart TB
    subgraph userJwt["Bearer User JWT"]
        roomsCRUD["GET/POST /rooms<br/>tokens · visibility · federated_exhibit · eligible_hosts · content_rating<br/>denied · kick · handover · takeover<br/>room_key/rotate"]
        fedRead["GET /federation/exhibits（s-1115）<br/>GET /federation/asset-authorities（s-1116）"]
        voiceReport["POST /moderation/voice_reports<br/>（音声通報。本文は認証とレート制限の後に読む）"]
    end

    subgraph fedS2s["Federation S2S（FederationS2S Plug）"]
        fedExp["GET /api/v1/federation/export/exhibits（s-1115）"]
    end

    subgraph roomTok["Bearer Room Token（+ PoP あり）"]
        hostKeys["POST host_keys · manifest_seal"]
        sceneGet["GET scene<br/>（active host）"]
        sceneWrite["POST/DELETE scene/entries · POST scene/save<br/>（active host + owner∪editor_subs）"]
        overlay["POST/DELETE overlay/entries<br/>（active host のみ・writer 不要）"]
        place["POST place_read · GET place_hashes<br/>GET room_key_epoch"]
    end

    subgraph internal["Internal Token"]
        rel["POST /internal/v1/relation_changed"]
    end

    opPub["GET /api/v1/operator（認証不要・IP RL・s-966）"]
    well["/health · /ready · jwks"]
```

---

## ドメイン深掘り（`world/`）

```mermaid
flowchart TB
    subgraph roomsPkg["rooms/"]
        catalog["catalog · catalog_preview · room<br/>scene.ex（facade）+ scene/（storage · save · save_patches）"]
        lease["lease.ex（facade）+ lease/（host_generation · succession）<br/>HostLeaseSweeper"]
        keys["room_key.ex（facade）+ room_key/（deny_list · policy_rotate）<br/>RoomKeyRotator · grace"]
        internalR["internal.ex"]
    end

    subgraph trustGate["門番"]
        token["token/keys.ex<br/>Room Token RS256"]
        wtTicket["wt_ticket.ex<br/>guest WT ticket（x0155）"]
        seal["manifest_seal.ex<br/>+ ManifestSealHash.Worker"]
        attest["host_attestation.ex"]
        spawn["spawn_ticket.ex<br/>assets JWT 消費"]
        auri["asset_uri.ex<br/>alch:// 検証・place_hashes 連携（s-814）"]
        ver["verifier/<br/>RippleEngine Behaviour<br/>DefaultRippleEngine<br/>（:save / :room_snapshot / :ownership / :grant 配線済み）"]
        pop["http_pop/"]
    end

    subgraph net["network/zenoh/"]
        adapter["adapter.ex · client.ex"]
        zenohex["zenohex_adapter.ex"]
        stub["local_stub_adapter.ex"]
    end

    subgraph s2s["他サーバ"]
        authJ["auth/jwks · verify"]
        assetsJ["assets/jwks"]
        access["auth_access.ex"]
        relEv["relation_events.ex"]
    end

    roomsPkg --> trustGate
    trustGate --> s2s
    token --> mtls["mtls_issuer.ex"]
    token --> alloc["allocation_token.ex"]
    token --> wtTicket
    adapter --> zenohex & stub
    ver -->|"verify_ripple/3 フック"| roomsPkg
```

guest `POST …/tokens` 成功時は Room Token / Allocation に加え **`wt_ticket` + `wt_endpoint`**（`aud` = 設定 Gateway URI、`renewable_until > exp`）。host には ticket を付けない。claim 正本は `protocol/testdata/wt_ticket/`。

### Verifier（OSS 境界）

| 置く（OSS） | 置かない（Proprietary / ライセンス境界） |
|:---|:---|
| `verifier/ripple_engine.ex` Behaviour | ライブ Frame Spot-Check |
| `default_ripple_engine.ex`（`:save` / `:room_snapshot` / `:ownership` / `:grant` の OSS 権限・不変条件を fail-closed 検証） | Proprietary 閾値ヒューリスティック |
| `noop_ripple_engine.ex`（常時 `:ok`・テスト／置換用） | |
| schema / ManifestSeal / サイズ門番・Save の `components` 全置換・duplicate 出所・**s-814 / s-1102 / s-1148** `StaticMesh`（`19`/`1900`）・`Texture2D`（`38`/`3800`）・`AvatarRoot`（`46`/`4600`）の `alch://` URI 構文正規化と未承認 `blake3` 混入防止（独立 `Texture2D` / `AvatarRoot` 用 `asset_tickets` の `World.SpawnTicket` 検証含む）、揮発 UI／アバター着用コンポーネント（`29`/`30`/`41`/`47` `AvatarWearer`）の Room Save 拒否、および `fields` パッチ `blake3` 出所検査（`World.AssetUri` / `PlaceHashes.from_scene/1` 連携、HTTP パス側） | |

**責務外（ライセンスとは別）:** `op_chain_hash` 照合は host/client 側。**s-1117**: `:save` / `:room_snapshot`（canonical scene entry 更新・ManifestSeal 発行）/ `:ownership`（部屋設定・deny-list・鍵ローテ・host succession）/ `:grant`（Room Token / Allocation・PlaceRead 発行）の 4 種すべてが `World.Verifier.verify_ripple/3` へ配線済み（`{:reject, _}` → 422、`{:error, _}` → 500、副作用前検証）。Save の正本 despawn ACL は件数しきい値ではなく権限（[P1-2](../../evaluation/archive/2026-12-12/improvement-plan-2026-12-12.md)）。

---

## 音声・未成年保護帯（x0146〜x014c・x0153）

world は **音声そのものを中継しない**（音声は Relay 経由で端末同士）。担当は「入れてよいか」「誰が発行を受けたか」「通報を検証して保管するか」。

```mermaid
flowchart TB
    classDef guard fill:#1b4332,stroke:#74c69d,color:#fff
    classDef dom fill:#4e2a8e,stroke:#d0bfff,color:#fff
    classDef store fill:#1d3557,stroke:#a8dadc,color:#fff

    subgraph gates["Token / Allocation 発行時の門番"]
        tos["tos_version.ex<br/>JWT の規約版 = 要求版"]:::guard
        age["age_tier.ex<br/>claim 欠落 → minor"]:::guard
        rating["content_rating.ex<br/>minor × 成人向け部屋を拒否"]:::guard
        p2p["voice_routing.ex<br/>allow_p2p は常に false"]:::guard
    end

    subgraph auditPkg["audit/"]
        log["connection_audit_log.ex<br/>発行メタデータ（本文なし）"]:::dom
        purgeLog["connection_log_purger.ex<br/>90 日保持"]:::dom
    end

    subgraph modPkg["moderation/"]
        reports["voice_reports.ex（facade）+ voice_reports/（intake · purge）<br/>pending → accepted・冪等"]:::dom
        parse["voice_report_intake.ex<br/>Port の戻り値の解釈"]:::dom
        verifier["voice_report_verifier.ex<br/>発行台帳との帰属 + Ed25519"]:::dom
        intake["voice_report_port.ex<br/>voice-report-intake Port"]:::dom
        slots["verify_slots.ex<br/>検証の同時実行上限"]:::dom
        windows["issuance_windows.ex<br/>発行区間の演算"]:::dom
        clip["clip_store.ex（facade）+ clip_store/（local · r2 · unconfigured）"]:::store
        purger["voice_report_purger.ex<br/>保持期限・墓標の再試行"]:::dom
    end

    gates -.->|"通過後に room_controller が記録"| log
    log --> purgeLog
    reports --> intake --> parse
    reports --> verifier
    parse --> verifier
    verifier --> log & slots & windows
    reports --> clip
    purger --> reports
```

主な箱のみを載せる（バックエンド補助の `voice_report_config` · `sig_v4` · `private_file` は省略）。

| 箱 | 責務の単位 | 保証しないこと |
|:---|:---|:---|
| `tos_version` / `age_tier` / `content_rating` / `voice_routing` | Token・Allocation 発行時の fail-closed 判定（誤設定は拒否側に倒す） | 年齢の証明（`age_tier` は自己申告の誕生日由来）、P2P 実接続（未実装） |
| `audit/connection_audit_log` | 発行ごとに、帰属項目（`user_id`・room・`jti`・`session_pub`・epoch・発行／失効時刻）と詳細項目（IP・port・証明書指紋・レーティング）を永続化。通常の参照・通報の検証は帰属項目だけを読み、詳細項目は専用の関数からしか読めない | 入室・発話の事実（発行は在室の証拠ではない） |
| `moderation/voice_reports` + `verifier` | 検証してから保存し、受理 = 永続。`(reporter, request_id)` で冪等。Clip PUT 前に `put_pending` 墓標（書けなければ PUT しない）。開いている所有行があるキーは sweep スキップ | 在室・聴取の証明、検証者に対する秘匿（E2EE ではない） |
| `moderation/clip_store` | 検疫専用の私有ストア（公開 CAS と別系統・HTTP の読出口なし） | バックエンド側の保存時暗号化と権限の最小化（運用項目） |

運用タスク: `mix world.audit.issuances`（帰属項目のみ。IP・port・証明書指紋・レーティングは出さない）・`mix world.voice_report.fetch`・`mix world.voice_report.close`・`mix world.federation.peer`（s-1115 連合台帳管理）。

---

## Application 子ども（起動時の箱）

`world/application.ex` が並べる主な子:

```mermaid
flowchart LR
    repo["Repo"]
    keys["Token.Keys"]
    authJ["Auth.Jwks"]
    assetsJ["Assets.Jwks"]
    placeH["PlaceHashes"]
    rotator["RoomKeyRotator"]
    sweeper["HostLeaseSweeper"]
    auditPurge["Audit.ConnectionLogPurger"]
    sealPool["ManifestSealHash Partitioner"]
    vrPool["VoiceReportPort Partitioner"]
    vrPurge["VoiceReportPurger"]
    fedFetch["Federation.Fetcher"]
    relayMon["Relay.HealthMonitor"]
    zenoh["Zenoh Adapter"]
    ep["WorldWeb.Endpoint"]
    metrics["Metrics.Server"]

    repo & keys & authJ & assetsJ & placeH & rotator & sweeper & auditPurge & sealPool & vrPool & vrPurge & fedFetch & relayMon & zenoh & metrics & ep
```
