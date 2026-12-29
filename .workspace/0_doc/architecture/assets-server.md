# assets-server

> **正本コード**: [`assets-server/`](../../../assets-server/)  
> **ステータス**: x0003（ローカル CAS + Quota）+ **x001c**（S3/R2 バックエンド）+ **x001d**（s3 時 GET は署名 URL 302）+ **x003f**（CasObject / BlobRef 分離 + `reserved_bytes` put 補償）+ **x004f**（BlobGrant 台帳）+ **x0054**（inventory PUT 経路）+ **x0058**（Personal Vault 薄皮）+ **x005c/x005d**（DriveNode folder/blob/prefab）+ **x005e**（Prefab.Payload スキーマ検証）+ **x005f/x0060/x0061**（take-out/put-back/roundtrip）+ **x0062–x0065**（Vcs promote/commit/ref/cert・ItemRef repo@rev）+ **x0096**（Origin Cert v1 tree/content hash）+ **x00c9**（VCS 内容アドレス DB + vcs-object Port + promote→CBOR Tree/Commit）+ **x00ca**（Origin Cert v2 Authorship/Release + `vcs_blob_origins`）+ **x00cb**（visibility / RepoRead / ItemRef 読取 / private 404）+ **x00cc**（negotiate / push / ブランチ保護）+ **x00cd**（HTTP negotiate/push + client vcs-store 最小）+ **x006b**（PlaceRead）+ **x006c**（GET 案 B）+ **x006d**（Drive HTTP list/take_out）+ **x006e**（Drive HTTP put_back）+ **x006f**（CasObject.access 列廃止）+ **x0074**（reserved reaper / orphan CAS GC）+ **x0075**（BLAKE3 常駐 Port）+ **x008d**（BLAKE3 Port プール）+ **x007f**（prefab take_out 多子展開）+ **x0086**（test hermetic: reaper/GC off + CAS tmp_dir）+ **x008b**（`/ready` + GET octet-stream/nosniff）+ **x00b5**（SpawnTicket 発行・JWKS）  

> **目標たたき台**: [assets-server-draft.md](assets-server-draft.md)（5 層全体）  
> **脅威（手口×対策）**: [assets-threat-model.md](assets-threat-model.md)

## 図上の位置

[overview.md](overview.md) の⑤⑥⑦経路のサーバー側。バイナリ置き場は **local disk** または **S3 互換（R2）**（env 切替）。s3 時の GET は **presigned URL へ 302**（client → R2 直 DL）。

## 方針（現行 = 案 B + x006f）

| | 内容 |
|:---|:---|
| **現行（x006c 案 B + x006f + x00cb）** | GET 可否の SSoT は **BlobGrant**、カバーする **PlaceRead**（x006b）、または **RepoRead**（読める repo の `vcs_repo_blobs`・x00cb）。`CasObject` は bytes メタのみ（`access` 列なし） |
| **移行段（x004f 案 A・完了）** | 台帳 + 任意 `grant_required`。GET 既定 capability は x006c で廃止。列は x006f で削除 |

## 保証すること / しないこと

| 保証する | 保証しない |
|:---|:---|
| メタ（CasObject / BlobRef / BlobGrant / QuotaLedger）を SQLite に置く | GLB/KTX2 本体を DB に置く |
| 不変バイナリを CAS（BLAKE3 キー）に置く。ダイジェストは常駐 `blake3-hash --serve` Port プール（x0075 / **x008d**；`PartitionSupervisor`；既定は **起動ホスト** `schedulers_online` / `BLAKE3_HASH_PARTITIONS`；リクエスト毎 CLI なし） | Group Vault；パーティション数超の並列・ストリーミング NIF；release ビルドホスト CPU 数の焼き付き |
| Spatial VCS: 決定的 CBOR codec（x00c8）+ assets `vcs-object` Port プール + 内容アドレス DB（`vcs_objects` / `commit_hash`）+ `promote_prefab`→Tree/Commit/`main`（**x00c9**）+ Origin Cert v2 Authorship/Release + `vcs_blob_origins`（**x00ca**）+ `visibility` / `vcs_repo_blobs` / RepoRead / ItemRef 読取・private 404（**x00cb**）+ `negotiate`/`push`/`protected`（**x00cc**）+ HTTP promote（`POST /api/v1/drive/nodes/:node_id/promote_vcs`、owner 限定・冪等・RL 付き・`DriveController` 応答の任意 `vcs_repo_id`）・negotiate・push + client `vcs-store` / `app` 結線（**x00cd / s-1105** / [assets-vcs-draft.md](assets-vcs-draft.md) §18.6） | fork / PR（§18.8+）；clone/fetch；販売ロック拒否・market 照合；未ログイン public 閲覧 |
| `Assets.Vault.personal/1` が Quota と一致する used/reserved/limit を返す（vault_id=`owner_sub` 暫定・x0058） | UUID vault_id 移行・`:read_only`・課金プラン連動 |
| `CasObject`（物理・所有者なし・size/mime のみ）と `BlobRef`（owner×blake3）を分離（x003f / x006f） | StorageVault / `:purchased` / `:mail_temp` |
| PUT finalize で uploader に `:owned` `BlobGrant`（x004f） | room スコープ grant・Manifest 連動付与以外の Grant 種別 |
| `POST /api/v1/inventory/blobs` は inventory 用パス契約（x0054）。中身は通常 PUT と同じ（常に owned Grant・x006f） | Vault 専用の表（現状は Quota 上の Personal ビューのみ・x0058） |
| Drive `take_out`（x007f / x00b5）: blob → 単一 blake3；prefab → Payload 子 mesh（`blake3`+`local_id`+任意 `trs`）。payload + 各子に Grant。欠落は全体 `:no_grant`。`room_id` 指定時は SpawnTicket 同梱（RS256・Origin Cert 鍵と分離）。単体 `POST /api/v1/spawn_tickets`。`save_prefab` / `create_prefab_node` / `promote_prefab` は子 Grant 必須（x00b4；拒否時 Quota/CAS 非消費；HTTP put_back は 403 `no_grant`）。`ItemRef` `repo_rev` は RepoRead + `vcs_repo_blobs`（x00cb；private 非オーナーは `:not_found`；索引欠落は `:incomplete_index`） | folder / vcs_repo take-out；payload blake3 を blobs に載せる；host 一括 spawn；鍵ローテーション自動化 |
| 同一 blake3 を `/blobs` と `/inventory/blobs` から別 owner が PUT しても共存（x006f） | mime/size 先勝ちの変更；CasObject あり・refcount=0 の GC |
| local GET は常に `application/octet-stream` + `nosniff`（x008b） | S3 オブジェクト側 Content-Type の強制；表示用 mime のサーバー配信 |
| local GET の読取失敗の分類（P2-10）: 認可通過後に `CAS.read` が `:not_found`（`cas_objects` 行はあるが bytes 無し）なら恒久 404 `not_found`。それ以外の I/O 障害（`eio` / `eacces` / `eisdir` 等）は 503 `storage_unavailable` + `Retry-After: 5`（理由は応答に出さず error ログのみ）。`alchemy_cas_get_storage_errors_total` が I/O 障害を別集計（`alchemy_cas_get_errors_total` の部分集合。403 は従来どおりどちらにも計上しない）。判定順は不変（行の有無 → Grant / PlaceRead / RepoRead → 読取） | 欠損 404 の自動修復（再 PUT のみ）；`Retry-After` の動的算出・クライアント側の自動リトライ；`cas_get_errors_total` から欠損だけを引く専用カウンタ；s3 の `presign_failed`（従来どおり 500）の再分類；一時障害と恒久的ディスク破損の区別（`eacces` 等は再試行で直らない）；読取失敗ログの集約・レート制限（障害中は 1 リクエスト 1 行の error ログ） |
| PUT: `quota_reservations` + `reserved_bytes` 予約 → TX 外 CAS put → used 振替。失敗時は**予約解放のみ**（compensate は CAS 非削除＝並行同一 hash 安全）（x003f / x0074） | Oban・署名 URL 直 PUT；S3 バケット全 listing |
| TTL 超過予約の reaper 解放 + CasObject 無し orphan bytes の grace GC（GenServer・x0074）。削除は quarantine→再検証→discard/restore。中断後は q-only を再試行し、CasObject ありなら restore 成功時のみ候補 drop | 実行中 PUT をゼロ失敗にする超短 TTL；S3 listing 全走査；exists? 一時障害の完全排除 |
| 予約行削除と `reserved_bytes` 減算は同一 TX（n==1 のときだけ減算）。空 PUT（0 bytes）可 | マイグレ前の blake3 不明 reserved（0 クランプ済み） |
| `ASSETS_CAS_BACKEND=local\|s3` で置き場切替（x001c）。**test では runtime が CAS env を無視**（x001e） | 公開バケット・CDN カスタムドメイン |
| test: ReservedReaper / OrphanGc は **起動しない**（`*_start: false`）。CAS 書き込み suite は `use …, cas: true`（tmp_dir + `Assets.CasTmp`・**async: false**）で隔離（x0086）。`run_now/0` 単体は継続。x001e boot `cas_path` 正本は `TestEnvIsolationTest` | 全 suite の async: true；`put_env` の数学的排他；並列フレーク 0 の証明 |
| s3 時 GET は短命署名 URL へ 302（x001d） | Upload の署名 URL 直 PUT |
| PUT の軽量ヘッダ検疫: `Assets.Quarantine.Worker` Behaviour を `:assets, :quarantine_worker` で差し込む。既定の `HeaderCheckWorker` は明示的な glTF Binary MIME に対するマジックバイト（`glTF`）検査のみ。拒否理由は `Quarantine.public_reason/1` の許可リストで固定コードに写し、未知・独自の理由は `"rejected"` に畳む | メッシュ整合性・深い形式検査；盗品判定・知覚ハッシュ・pgvector 類似度（Proprietary 層。この OSS ツリーには置かない） |
| Quota 超過のアップロード拒否（既定 1GiB；`used + reserved`） | **現行の範囲外**: 課金連動 Quota；pgvector 類似検疫（Proprietary。この OSS ツリーには実装しない）。**まだ保証しない運用水準**: Ash 本格導入 |
| Origin Cert 署名鍵の起動時読み込み（**s-1203**）: `config/runtime.exs` が `ORIGIN_CERT_PRIVATE_KEY_PATH`・`ORIGIN_CERT_KID`・`ORIGIN_CERT_GENERATE_KEY` を読み、`Assets.Vcs.Cert.SigningKey` が暗号化なしの PKCS#8 Ed25519 PEM から公開鍵を導出して `:cert_signing_priv_key` / `:cert_signing_pub_key` を設定する。本番は絶対パス必須で、パス未設定・ファイル欠落・不正な鍵・不正な `kid` では起動を止める。鍵の自動生成はファイルが無く自動生成が有効なときだけ行い（本番は既定で無効、`ORIGIN_CERT_GENERATE_KEY=true` で有効化。dev / test は既定で有効）、既存ファイルは上書きしない。ログとエラーには鍵の内容を出さない | 既存 Cert の再署名；外部 KMS 連携；複数 `kid` の並行検証；鍵ローテーションの自動化 |
| auth `sub` を **PUT・Quota の所有者キー**、Grant の `grantee_sub` として使う | — |
| GET は常に **当該 `auth_sub` の BlobGrant**、またはカバーする **PlaceRead**（x006b / x006c） | License Token / market Webhook；Bearer 単独の認証済み capability |
| PlaceRead 検証は world JWKS（`WORLD_JWKS_URL` / `WORLD_JWT_ISSUER`）。`sub` 一致必須。hash ∈ **seal-time scene** のみ（`extra_blake3` 無効）。place_hashes 応答の identity 照合 | PlaceRead TTL 専用 UI；連合ミラー；extra による inventory バイパス |
| client は受理済み `world_seal` + Room Token で PlaceRead を取得し `x-alchemy-place-read` 付き GET（x006c） | PlaceRead 期限前の専用リフレッシュ UI |
| `ASSETS_METRICS_ADDR`（または `ASSETS_METRICS=1`→`127.0.0.1:9103`）時のみ **専用 loopback Bandit** で `GET /metrics`（x0049）。公開 Endpoint には載せない | OTLP / PromEx / Tunnel・公網スクレイプ；Phoenix 同一ポート上の `/metrics` |
| 接続前運営確認 `GET /api/v1/operator`（**s-966 / s-1101**）: `Assets.Operator` が `OPERATOR_ID` / `OPERATOR_DISPLAY_NAME` / `OPERATOR_HANDLE_DOMAIN` を起動時検証（s-963 と同一規則；不正・片欠けは fail-fast、全未設定は従来どおり起動）。認証不要・IP レート制限（`operator_info`・429）付きで公開し、設定時は `{"schema_version": 1, "operator_id", "display_name", "handle_domain"}` の 4 項目のみ、未設定時は `404`（`errors.code == "operator_not_configured"`）を返す。Client 側（`s-1101`）が Auth / World と並列照合し、`operator_id` 不一致・`3xx`・未知 `schema_version` 時はランタイムゲート（`AssetsOperatorGate`）で自動 Bearer 送信を fail-closed 抑止する。既存の `spawn_ticket_issuer`（`alchemy-assets`）・Origin Cert 鍵契約は不変 | DNS / ドメイン所有権の機械的検証・公認フラグ（`verified` 等）付与；複数運営間のクロスドメイン Assets 認可（P2+ 連合） |
| アカウント紐づけ着用中アバター永続化（**s-1155**）: `Assets.Profile` / `Assets.Profile.EquippedAvatar` と `GET / PUT / DELETE /api/v1/profile/equipped_avatar`（`:user_auth` + IP×`sub` レート制限 `profile_equipped_avatar`）。`PUT` は対象 `drive_node_id` の所有者一致（非所有 `403`・不存在 `404`）・`AvatarRoot (kind=46)` を含む有効な Schema v2 Prefab（非アバター `422`）・全参照 `blake3` の `BlobGrant`（欠落 `403`）を fail-closed 検証して原子的 Upsert。`GET` は毎回再検証し、ノード削除済み・Grant 失効・CAS 欠損時は未所有アバターを返さず `200 {"equipped_avatar": null}` へ fail-closed フォールバック（任意 `?room_id=` 指定時は短命 `SpawnTicket` を同梱）。`DELETE` は冪等 `204`。Prefab Schema v2 `Subtree` は `ComponentKind 1..=46`（揮発 `AvatarWearer = 47` 拒否）および `StaticMesh`/`Texture2D`/`AvatarRoot` の `alch://` URI から参照 `blake3` を抽出して `children` 宣言と Grant 検証を強制 | 未認証・匿名ユーザーの永続アバター保存；複数運営越境の着用権・`market-server` 課金 License Token 検証（BSL 境界）；複数プリセット同期 |

## GET capability モデル（現行 = 案 B・コード一致）

`GET /api/v1/blobs/:blake3` の門番:

| 検査 | 現行 | 備考 |
|:---|:---|:---|
| Bearer JWT（auth JWKS） | **必須** | `AuthenticateUser` → `auth_sub`。未認証は 401。共有 JWKS は失敗クールダウン + async miss（x008c）；fetch 後も空なら最大 30s キャップの指数バックオフで能動再取得（#310；`fetch_on_start: false` では初回 miss/refresh が空のまま残したあとから）。空のあいだは従来どおり 401 |
| blake3 が `cas_objects` に存在 | **必須** | なければ 404 |
| `auth_sub` が当該 hash の `BlobGrant` を持つ **または** PlaceRead がカバー | **常時**（x006c） | どちらも無ければ 403 |
| License / 購入証明 | **しない** | draft / market 後続 |
| 公開バケット直リンク | **しない** | s3 でも API 経由の短命 presigned GET（302） |

**存在オラクル（意図）**: 未存在は **404**、Grant/PlaceRead 無しは **403**。存在有無は区別できる（本 API は存在秘匿を保証しない）。

意図する運用前提: 部屋メッシュは **入室済み client** が PlaceRead（または uploader の `:owned` Grant）で GET。inventory / Drive は Grant。公開読取 API は `Blobs.fetch/2` のみ（門番なし `download/1` は置かない）。

PUT（`POST /api/v1/blobs`）は実バイト再送（PoP）必須。`x-alchemy-blob-access` はパースしない（x006f）。インベントリ用は **`POST /api/v1/inventory/blobs`**（x0054）で同じ upload（常に `:owned` Grant）。`auth_sub` で `reserved_bytes` 予約 → TX 外 CAS put → `BlobRef` + `:owned` `BlobGrant` 確定と used 振替。同一 owner の再 PUT は `:existing`（Quota 非加算）。**別 owner の同 bytes は自 ref + 自 Grant を作成し自 Quota を消費**（CAS は put_if_absent；mime/size は先勝ち）。補償パスは **予約解放のみで CAS.delete しない**。

## 層の境界

| 層 | 置くもの | 置かないもの |
|:---|:---|:---|
| DB (Ecto SQLite) | CasObject(size/mime)、BlobRef、BlobGrant、QuotaLedger、QuotaReservation、CasOrphanCandidate | GLB/KTX2 本体；`access` 列 |
| CAS local | 不変バイナリ（BLAKE3 hex ファイル名） | ユーザー階層・権限 |
| CAS s3（R2） | 同上（キー = prefix + BLAKE3） | JWT / Quota |
| HTTP API | 門番・PUT 代理・GET（local=代理 / s3=302） | ストレージ固有の永続 URL 契約 |
| client | download（リダイレクト追従）+ BLAKE3 + wgpu | サーバー側メッシュ処理 / LOD |

## API

| Method | Path | Auth | 内容 |
|:---|:---|:---|:---|
| GET | `/health` | 不要 | 生存確認（liveness・依存非検査） |
| GET | `/ready` | 不要 | 準備確認（Repo + BLAKE3 Port プール・x008b / x008d） |
| POST | `/api/v1/blobs` | Bearer | raw body アップロード。owned Grant 付与 |
| POST | `/api/v1/inventory/blobs` | Bearer | インベントリ用パス（x0054）。中身は通常 PUT と同じ（x006f） |
| GET | `/api/v1/blobs/:blake3` | Bearer（任意 `x-alchemy-place-read`） | 常時 Grant **または** PlaceRead カバー（x006c）。local: 200 `application/octet-stream` + `nosniff`（CasObject.mime は Content-Type に使わない・x008b）/ s3: 302 |
| GET | `/api/v1/drive/nodes` | Bearer | owner Drive 一覧（`parent_id` 任意・x006d；各行に任意 `vcs_repo_id` を含む・s-1105） |
| POST | `/api/v1/drive/nodes/:node_id/promote_vcs` | Bearer（RL 付き） | owner Prefab → VcsRepo 昇格（冪等・`repo_id`/`default_branch`/`head_commit_hash` 返却・s-1105） |
| POST | `/api/v1/drive/take_out` | Bearer + JSON `{node_id, room_id?}` | blob: 単一 blake3；prefab: 子 mesh 列（`blake3`+`local_id`+任意 `trs`・x007f）。`room_id` 指定時は `spawn_ticket` + `expires_in`（x00b5）。host には node_id を渡さない |
| POST | `/api/v1/drive/put_back` | Bearer + JSON `{name, payload, parent_id?}` | Prefab.Payload 検証 → `save_prefab`（x006e；部屋 entity は変更しない） |
| POST | `/api/v1/spawn_tickets` | Bearer + JSON `{room_id, blake3s}` | Grant 確認後 SpawnTicket 発行（x00b5） |
| GET | `/api/v1/profile/equipped_avatar` | Bearer（RL 付き・任意 `?room_id=`） | 自アカウントの現行着用中アバター解決結果（未設定／削除／Grant 失効時は fail-closed `null`、`room_id` 指定時は短命 `spawn_ticket` 同梱・s-1155） |
| PUT | `/api/v1/profile/equipped_avatar` | Bearer + JSON `{drive_node_id}`（RL 付き） | 所有者・`AvatarRoot` Prefab・全参照 `blake3` Grant 検証後に原子的 Upsert（s-1155） |
| DELETE | `/api/v1/profile/equipped_avatar` | Bearer（RL 付き） | 着用中アバター解除（冪等 `204`・s-1155） |
| GET | `/.well-known/jwks.json` | なし | SpawnTicket RS256 公開鍵（秘密鍵は出さない・x00b5） |
| GET | `/api/v1/quota` | Bearer | `{used_bytes, reserved_bytes, limit_bytes}`（自 `auth_sub`） |

## 最小オブジェクトモデル

| エンティティ | 役割 |
|:---|:---|
| CasObject | `blake3` PK + `size` + `mime`（**物理メタ。所有者なし・access なし・x006f**） |
| BlobRef | UNIQUE(`owner_sub`, `blake3`) → CasObject（**Quota 単位**） |
| BlobGrant | UNIQUE(`grantee_sub`, `blake3`) + `grant_type`（**権利台帳。GET の SSoT の一方・x006c**） |
| QuotaLedger | `owner_sub` + `used_bytes` + `reserved_bytes` + `limit_bytes` |
| QuotaReservation | `owner_sub`×`blake3` + `bytes` + `reserved_at`（TTL reaper・x0074） |
| CasOrphanCandidate | `blake3` + `noticed_at`（grace 後 GC・x0074） |
| Vault（薄皮） | `Assets.Vault.personal/1` — QuotaLedger 上の Personal ビュー（表なし・x0058）。`vault_id = owner_sub`（暫定） |
| DriveNode | `node_id` UUID PK + `owner_sub` + `parent_id` nullable + `kind`（folder/blob/prefab/vcs_repo）+ `name` + `blake3` nullable + `vcs_repo_id` nullable（x005c/x005d） |
| EquippedAvatar | `owner_sub` PK + `drive_node_id`（アカウント単位 1 件の着用中アバター参照正本・s-1155） |
| Prefab.Payload | JSON スキーマ（schema_version=1 + children[{local_id, blake3, trs?}]）+ 非有限 TRS 拒否（x005e） |
| VcsRepo | `repo_id` UUID PK + `owner_sub` + `node_id` nullable（x0062） |
| VcsCommit | `commit_hash` PK + `tree_hash` + `generation` + `author_sub` + `created_at_ms` + `message`（内容アドレス・x00c9） |
| VcsRef | `ref_id` + `repo_id` + `name` + `kind`（branch/tag）+ `commit_hash` + `is_frozen`（Tag は true、x0064 / x00c9） |
| VcsCert | `cert_id` + `subject_sub` + `cert_kind`（commit/release）+ `target_id`（commit_hash）+ `repo_id`/`tag_name`（release）+ `issued_at_ms` + `kid` + `message_version` + `target_hash` + `signature`（Ed25519・x00ca）。Authorship は commit あたり 1 行（subject=`Commit.author_sub`）；Release は repo+tag あたり 1 行（owner・tag 束縛）。署名は TX 外。オフライン検証は明示 pub key（省略時は現行鍵；`kid` ルックアップなし）。v1 廃止 |
| VcsBlobOrigin | `blake3` PK + `first_commit_hash` + `author_sub` + `first_seen_at`（先願 1 行・x00ca） |
| ItemRef | 型: `{:blake3, hex}` \| `{:repo_rev, repo_id, rev}`。`Assets.ItemRef.resolve/2` でブロブ参照解決（x0063）；`repo_rev` は RepoRead + `vcs_repo_blobs`（x00cb；private 非オーナーは `:not_found`；索引欠落は `:incomplete_index`、`:no_grant` と分離） |

```mermaid
flowchart LR
  UserRef[auth_sub] --> QuotaLedger
  UserRef -->|"PUT"| BlobRef
  UserRef -->|"PUT owned"| BlobGrant
  BlobRef -->|"blake3"| CasObject
  BlobGrant -->|"blake3"| CasObject
  CasObject -.->|"blake3 key"| CASLocal[(Local_CAS)]
  CasObject -.->|"blake3 key"| CASR2[(R2_S3)]
  Client -->|"GET Bearer"| API[assets_HTTP]
  API -->|"Grant or PlaceRead"| CASLocal
  API -->|"s3 302"| Client
  Client -->|"presigned GET"| CASR2
```

## 起動

```bash
cd auth-server && docker compose up -d && cd ..
cd assets-server && docker compose up -d
bash .scripts/smoke-assets.sh
bash .scripts/smoke-assets-glb.sh   # Coin fixture → CAS
# R2 + 302: .workspace/0_doc/manual/assets-cas-r2.md · bash .scripts/smoke-assets-r2.sh
```

## 後続

- **インベントリラダー（B+2→C+3）**: [inventory-ladder.md](../../roadmap/inventory-ladder.md)。Wave 0–4 **done**（x0054–x0065）。**x006d** take-out + **x006e** put-back UI + **x007b** scene despawn + **x007f** Prefab 多子展開 / Live Inventory / XR→Desktop 委譲。
- **PlaceRead（x006b）+ 案 B（x006c）+ access 列廃止（x006f）**: **done**。PlaceRead TTL UI / take-out `extra_blake3` は後続
- [assets-server-draft.md](assets-server-draft.md) の Vault / purchased / 5 層
- [assets-threat-model.md](assets-threat-model.md) 目標列（予約期限ジョブ・Immutable Tag・配信ドメイン分離・Safe HTTP・jti 等）
- カスタムドメイン / CDN キャッシュ本配信
- 署名付き Upload（client → R2 直 PUT）— Content-Length 固定署名を必須に
- Ash、pgvector
- Origin Cert 鍵の外部 KMS 連携・ローテーション自動化・複数 `kid` の並行検証（鍵ファイルの起動時読み込みは s-1203 で対応済み）。v1→v2 自動再署名なし（x00ca で v1 廃止）
- VcsRepo 共有・fork・Transfer（現在 owner-only）；販売ロック拒否・market 出品照合
