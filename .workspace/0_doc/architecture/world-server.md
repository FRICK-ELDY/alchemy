# world-server

> **正本コード**: [`world-server/`](../../../world-server/)  
> **ステータス**: x0028（Room 永続 Ash/SQLite）+ x0027 / x002c（DemoScene + 初期 TRS）+ x0026 seal + x0025 attestation

## 図上の位置

[overview.md](overview.md) の運営側コア — 案内所・門番。Slice B では **Room Token 発行**、Slice B.5 で **auth-server ユーザー JWT 検証** を追加。

## 保証すること / しないこと（Slice B.5）

| 保証する | 保証しない |
|:---|:---|
| Room の作成（Ash + SQLite。`owner_sub` + DemoScene + `visibility`・x0028/x0034） | Group ACL |
| `GET /api/v1/rooms` カタログ（見える Room のみ・秘密なし・x007c）。**x0080**: 非 mine は `state=active`+未期限切れ lease のみ；`?mine=1` は dormant 定義も可。要約に `state` / `active_host_sub` | Frame 到達保証；`room_key` / `wire_cap` の一覧同梱 |
| `owner_sub`（永続）と `active_host_sub`（計算ホスト）の分離。`POST …/handover` / `POST …/takeover`（CAS）/ host lease 失効で昇格・休止。Host Token は live/claimed host または unclaimed dormant からの owner 再開に限定（x0080）。**#308**: Token 発行だけでは `state=active`+live lease にしない；初回 host mutating（`host_keys` / scene 書込 / seal / overlay）で live 化。takeover / handover accept は claim（dormant + `host_lease_expires_at`=`host_claim_ttl_seconds` 既定 900s）のみ。TTL 超過は lease_view 投影 + sweeper で解放（owner `handover(nil)` 以外の回復） | 偽 Zenoh Notice 単独での Host Token；pose/grab のシームレス継承；Room 行の物理 DELETE；カタログの実 Frame 到達 |
| canonical scene 書き込み（`POST/DELETE …/scene/entries`）は **active_host かつ** `owner_sub` ∪ `editor_subs`（x009d）。非 writer → 403 `scene_writer_forbidden`。`Rooms.set_editor_subs/3` は owner のみ。**x00b7–x00b9 / S12 / P1-2**: `POST …/scene/save` で overlay→canonical 原子マージ＋任意 `spawns`/`despawns`/`parents`/`fields`／**`components` 全置換**／duplicate **出所検査**＋overlay clear（同 writer 門番・packed CAS；Save `spawns` は SpawnTicket 検証）。Save は `World.Verifier.verify_ripple(room_id, :save, ctx)`（既定 `DefaultRippleEngine`）経由で **権限ベース**の canonical despawn ACL: **owner** は正本の非 user_root を全削除可（件数しきい値による誤拒否なし）；**非 owner writer** は正本非 user_root の despawn が 1 件でもあれば 422 `destructive_save_rejected`（1 件残し回避不可）。通常のライブ Take out は overlay 経由のため Save の `spawns` は空。**`op_chain_hash` は world では照合しない**（host/client の EditCommit / catchup / snapshot 側） | Dash Permissions 本体（器は x00b6）；Moderator ロール；`:room_snapshot` / `:ownership` / `:grant` の `verify_ripple` 本番呼び出し（Save 以外は未配線） |
| `session_overlay`（x009e / x00b5 / #305 / **x0109** / **x011b** / **#445**）: active host が `POST/DELETE …/overlay/entries`（**atomic packed CAS**）。ライブ inventory/`…/edit` Spawn・overlay 由来 Despawn の共有面（未 Save 可視・ManifestSeal 一致；dormant で消える）。POST 追記は assets SpawnTicket 必須。GET/seal/PlaceHashes は **composed**。dormant / lease expire / takeover / expired activate / **accept cutover** で entries 破棄 + overlay rev bump（**nominate は維持**・#445；self-renew は保持）。**canonical 更新**（save / scene CAS）では overlay rev → **0**（save は entries も空；scene CAS は entries 保持）で packed 単調を保ち stride 上限から復旧。**空 overlay + 空 patches の Save 短絡**（x00b7）は CAS せず rev 据え置きのため天井解除しない；空 overlay × 天井の回復は scene CAS または非空 Save（**x011b**） | 未 Save overlay のクラッシュ耐性；参加者台帳の永続化；空 Save 短絡での ceiling 解除 |
| takeover は visibility に加え **owner ∪ `eligible_host_subs`**（空 = owner のみ・x009e）。`PUT …/eligible_hosts` で owner 設定。非 eligible → 403 `takeover_forbidden` | 署名付き HostDelegation JWT |
| handover 二段階（x00a1 / #308 / **#445**）: `POST …/handover` は candidate 記録し **現行 live/claimed host を維持**（make-before-break）。`POST …/handover/accept` で CAS して **claimed host**（`active_host_sub`・dormant・`host_lease_expires_at`=claim TTL；前 host が live でも cutover 可）。live+Public は初回 host mutating。null target → dormant + candidate/claim クリア。pending 中の再 `handover(other)` は **candidate 差し替え**（cancel 不要）。**未期限切れ candidate 中は takeover / unclaimed owner resume による横取り不可**（前 host 自身の renew/Token は可；cancel は `handover(null)`；期限切れは projection + sweeper で消える） | Presence / Server Operator の world 検証；accept / claim TTL の長寿命永続；旧 host プロセスの即停止 |
| 短命 Room Token（RS256）の発行（**`cnf.spk` = session_pub・x003e**） | Friendship 正本（auth）。Token 前に S2S 照会；`jkt` 互換 |
| 7段階公開範囲 ACL（Token 発行時・x0034–x0036） | unfollow 単独の既発行 Token 即時失効（TTL まで有効） |
| 短命 mTLS（x0066）: Token 発行時の任意 `csr_pem` → **CSR Subject 無視**・role CN（`alchemy-host` / `alchemy-guest`）で client cert 署名。応答 `mtls`（`client_cert_pem` / `ca_cert_pem` / `expires_at`）。NotAfter ≈ Token soft TTL（x0068）。CA 未設定時は `csr_pem` を無視して Token のみ（Relay Agent 併存） | QUIC；zenohd 側の JWT；IP allowlist；Agent 退役必須化 |
| Room 鍵 AEAD 配布（x0069）: Room 作成時に 32B `room_key` + `wire_cap` を発行。Token **応答 JSON**（JWT claims 外）に `room_key`（URL-safe base64）/ `wire_cap` / `room_key_epoch` を同梱。Zenoh 平文の機密性正本は AEAD；`wire_cap` はルーティングのみ | `wire_cap` トピック名の秘匿；入室者同士の鍵 forward 秘匿；Allocation JWT への `room_key` 載せ |
| Room 鍵寿命（x007e / x00a0 / **x00d2** / **x00d7** / **x0105** / **x010e** / **#405**）: `room_key_epoch` + Token JSON；visibility **縮小** / owner `POST …/room_key/rotate` / owner `POST …/kick`（`denied_subs` 追加と **1 CAS**；active host なら同 CAS で lease/claim/overlay クリア）/ 定期（`ROOM_KEY_ROTATE_HOURS` 既定 24）/ auth `relation_changed`（`affected_owner_subs` の social visibility・`event_id` 冪等）で回転；直前世代は `RoomKeyGrace`（≈ Token TTL・メモリのみ）→ **host Token** に `room_key_prev*` として同梱（guest には載せない）。probe は `GET …/room_key_epoch`（Room Token・PoP 不要；応答に `denied_subs`）で epoch 不変時は Token 再発行しない。host は ≈3s probe + 任意 IPC `KICK_EVICT` で deny を取り込み Presence reclaim / Intent session 破棄 | 3 世代以上の受理；world 再起動後の旧鍵；Allocation/Relay への `room_key` 配布；Zenoh epoch bump ヒント；既発行 Room Token JWT 即時失効（TTL；新 epoch AEAD は閉じる；host mutating は deny 再確認）；auth outbox 再送は auth 側（x00d7）；Moderator ロール；presence 実リスト UI；probe/IPC 無しのサブ秒追い出し |
| kick 拒否リスト（**x0105** / **x010e** / **#405** / **#406**）: Room `denied_subs`（JSON）。`POST …/kick` は owner のみ・deny+rotate 1 CAS（既 deny / 並行同 target は idempotent・再 rotate しない）。kick は一致する `handover_candidate` をクリア。**x010e**: 対象が `active_host_sub`（live / claimed）なら同 CAS で dormant・lease/claim クリア・overlay クリア（stride 上限は takeover と同型で kick 全体 `:invalid_revision`）；`renew_host_lease` / `ensure_active_host` / `authorize_host_role` と takeover / accept / activate CAS も deny を見て拒否（403 `sub_denied` / conflict）。`PUT …/denied` は絶対置換（追加時は同 CAS rotate+host revoke、縮小は epoch-CAS）。Token 発行・takeover・handover accept / **nominate** で拒否（403 `sub_denied` / `*_forbidden` / 422 `invalid_target`）。owner は deny 対象にならない。**#405**: host が deny を知った時点で対象の Presence / Intent を切る（AEAD prev grace 中でも入力拒否）。**#406**: `GET /rooms` カタログは denied viewer の行を省略（`role_hint=joinable` のまま残さない；undeny で ACL どおり復帰） | 既発行 JWT 即時 revoke（TTL；host 門番の deny 再確認で mutating は止める）；Editors/Eligible 一括 Permissions UI；auth 側の部屋 kick；`eligible_host_subs` / `editor_subs` からの kick 対象除去；shrink-only PUT での leftover claim 掃除；owner 以外 host による永続 deny；カタログに `denied`/`kicked` の `role_hint` を載せる UI |
| 3 段階レーティング門番（**x0146**）: Room `content_rating`（`all_ages` / `adult_social` / `nsfw`・既定 `all_ages`・`POST /rooms` の任意 `content_rating`・名前は protocol `ContentRating`（x0144）の `CONTENT_RATING_<NAME>` を小文字化したもの；`UNSPECIFIED` は不正値）。auth JWT `age_tier`（**申告 `birthday` ベース**・x0145）が `"adult"` 以外（`"minor"`・欠落・未知・匿名）は **fail-closed で minor** 扱い。minor は **作成 / カタログ / `GET /rooms/:id` / Token（= Allocation）/ takeover / handover / handover accept** で `adult_social` / `nsfw` を **サーバー側**で遮断（Hard AccessGate・403 `content_rating_forbidden`；owner も免除なし）。show / Token / takeover は visibility ACL の**後**に判定（不可視の部屋のレーティングを minor に漏らさない）。handover / accept は CAS 前に判定するため visibility ACL・呼び出し元認可より**先**（成人レーティング部屋への 403 種別で minor に開示されうる）。`POST /rooms` の `content_rating` は省略 / JSON null で `all_ages`、minor × 成人指定の 403 は room_id / visibility 検証（422 / 409）より先。カタログは SQL バケット内で除外（成人室が minor の `all_ages` 窓を押し出さない）。作成の不正値は 422 `invalid_content_rating`。カタログ / show / Token 応答に `content_rating` を載せる。**昇格（x0147）**: owner が `PUT /rooms/:room_id/content_rating`（`content_rating`）で **stricter な帯へのみ**変更でき（`all_ages` < `adult_social` < `nsfw`）、同一 epoch CAS で `room_key` / `room_key_epoch` を回転して旧鍵を `RoomKeyGrace` に退避する（**旧鍵は host 側 prev grace ≈ Token TTL の間 host で開けうる**）。再 Token は x0146 で minor を 403 / adult は新 epoch で成功。評価順は parse（422）→ 目標 tier ゲート（403）→ 部屋取得（404）→ owner（403）。CAS 競合中に同等以上へ到達済みなら成功（応答は保存済みレーティング）。同一値は no-op（回転なし）・降格は 422 `rating_demote_forbidden`・不正値は 422 `invalid_content_rating`・非 owner は 403 `owner_only`・呼び出し元 tier が**目標**レーティングを持てない（minor）なら 403 `content_rating_forbidden`。`denied_subs` には追加しない | 実年齢の証明・保護者同意；発行済み JWT の `age_tier` 鮮度（TTL 内は発行時固定）；`"minor"` を厳密な 13–17 と解釈すること；**発行済み Room Token / JWT の個別即時 revoke・昇格時の active host / lease の即時クリア（minor が host の場合は再 Token 不可で失効に任せる）・降格・連合へのレーティング伝播・通報 / 監査**；クライアント UI フィルタ（x0148）；連合 / P2P / 監査ログ；handover **nominate** 対象（被指名者）の tier 検査（accept / Token 発行で遮断）；minor owner による owner-only 設定系（visibility / kick 等）の遮断；レーティング自体の秘匿（visibility が通る相手には開示；handover / accept は ACL 前に判定するため非参加の minor にも開示されうる） |
| 利用規約バージョンゲート（**x014a**）: `config :world, required_tos_version`（env `WORLD_REQUIRED_TOS_VERSION`）と auth JWT `tos_version` を**文字列完全一致**で照合し、`POST /api/v1/rooms/:room_id/tokens`（= Token + Allocation）で 未設定・空・欠落・不一致を **fail-closed 403 `tos_reconsent_required`**。部屋取得・ACL より前に判定（部屋の存在を漏らさない）・metrics `token_issue_errors_total` には計上しない（`room_token` rate limit バケットは通常どおり消費）。匿名（JWT なし）は `allow_anon_tokens` のときのみ通過。カタログ等は対象外。公開順は auth → world（[tos-version-publish.md](../manual/tos-version-publish.md)）。**x0154 Phase 2b:** Compose で要求版切替後の 403 と、同状態でも空ボディ `voice_reports` が 201 になることを検証済み | 既発行 Room Token の即時失効（TTL 満了・次回更新で遮断）；版の大小比較（等値のみ）；規約同意の履歴・同意そのもの（auth の責務）；takeover / handover 経路への同ゲート（Token 発行経路のみ） |
| 音声経路門番（**x014b**）: `World.VoiceRouting.allow_p2p/1` が音声 P2P 可否の**唯一の判定点**で、本波は入力に関わらず**定数 `false`**（P2P トランスポートが存在しないため判定ロジックを先行実装しない）。`POST /api/v1/rooms/:room_id/tokens` 応答に `allow_p2p: false` を常時刻印し、全入室セッションを `relay-server`（`zenohd`）経由に固定する。副作用・I/O・`AuthAccess` 照会を持たず、`/tokens` の S2S 呼び出しは既存の visibility ACL（social のみ）から増えない。接続先が peer を開かないことの観測は **client / [x0154](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md)**（Compose `peers_zid`）；world は定数刻印のみ | P2P 実接続（ICE / QUIC 交渉）と `minor`・非相互フレンド・S2S 失敗を見る本判定述語（P2P 実装波で同関数内に追加）；改造クライアントによる Alchemy 外での IP 交換；Relay / world からの IP 秘匿；申告ベース `age_tier` の実年齢証明；発行済み Token の `allow_p2p` 即時変更（TTL 内は発行時固定） |
| 接続メタデータ監査ログ（**x014c**）: `POST /api/v1/rooms/:room_id/tokens` 成功時に `connection_audit_logs`（SQLite・`World.Audit.ConnectionAuditLog`）へ**発行メタデータのみ**（`user_id` / `room_id` / `room_jti` / `session_pub_spk` / `room_key_epoch` / `client_ip` / `client_port`（直接接続のみ）/ `content_rating` / `cert_fingerprint`（world が mTLS を同時発行した場合・`World.MtlsIssuer` の証明書 DER SHA-256）/ `allocated_at` / `expires_at`）を 1 行記録（音声・チャット本文・`room_key`・生 JWT・秘密鍵は**保存しない**。`client_ip` は信頼済み Proxy 境界で解決した値のみ・`allocated_at` / `expires_at` は発行 Token 自身の `iat` / `exp`）。応答構築前に書き込み、**失敗時は資格情報を載せず 503 `audit_log_unavailable`**（`token_issue_errors_total` に計上）。401 / 403 / 404 / 422 では書かない。再発行は別行で、窓照会 `list_issuances/4` は重なる全行を返す。照会（`list_issuances/4` / `list_issuances_for_key/4`）と `report_snapshot/1` は IP・ポート・fingerprint を含めない（x0153 向け）。`World.Audit.ConnectionLogPurger`（GenServer・新規依存なし・`connection_audit_retention_days` 既定 90・`connection_audit_purge_ms` 既定 1h）が `allocated_at` から保持期間（既定 90 日）を超えた行を有界バッチで `DELETE` | 通話音声・チャット本文の収集；入退室・聴取の証明（発行実績のみ）；Proxy 経由のクライアント TCP ポート（`nil`）；他プロセス発行証明書の fingerprint；purge 後の復元；複数ノード間の厳密な単一パージ；通報案件の IP / ポート複写；監査行が応答の到達を意味すること（書込は応答前）；`allow_anon_tokens` 時の `user_id`（呼び出し元申告の `sub`）の真正性・形式（不正な `sub` は記録失敗として 503・`token_issue_errors_total` に計上）；設定で 90 日超にした保持；`:connection_audit_purge_ms` を 0 以下にしたときのパージ；SQLite writer 競合時の可用性（`/tokens` は fail-closed で 503） |
| 音声通報受付・隔離保存（**x0153**） | 通報に添えた音声の改ざん・他人の鍵での詐称・超長尺／巨大本文による Port・CPU 飽和；部分失敗で「受付済み」と誤返答；証拠への無統制アクセス | `POST /api/v1/moderation/voice_reports`（Bearer auth JWT + `voice_report` 専用短長窓 RL・IP+user）。クエリ `room_id` / `target_sub` / `reason`（`grooming_minor` / `extortion_crime` / `harassment` / `nsfw_in_all_ages`）/ `request_id`（8–64 文字・冪等キー）、本文は生の `VoiceReportClip`（空なら音声なし通報＝オブジェクトを作らない）。**本文は認証と RL の後**に `WorldWeb.VoiceReportBody` が content-length 事前拒否＋64 KiB チャンクの実受信バイト／総読取時間で有界に読み（413 / 408）、Endpoint の `DeferVoiceReportBody` により汎用 `Plug.Parsers` / PoP raw-body 保持へ渡さない。解析・BLAKE3 は `alchemy-protocol` の専用 Rust Port `voice-report-intake`（Manifest 用 Port と別プロセス・別パーティション・パケット上限＝本文上限・デコード前後上限・`seq` 重複拒否）、**発行記録照合と Ed25519 検証は OTP**（`World.Moderation.VoiceReportVerifier`；署名検証は `VerifySlots` で同時実行数を有界化し超過は 503 `verification_busy` + `retry-after`）。通報者・対象は同室・**同 `room_key_epoch`** で `[allocated_at, expires_at]` が重なる発行行を要する。添付の各ストリームの `epoch` と全フレームの `timestamp_ms` は、その epoch で**両者の有効期間が重なった区間**（±skew）に収まること（過去の別 epoch の同席は流用しない・外れは 422 `no_shared_issuance` / `timestamp_outside_issuance`）。添付の各ストリームは `sender_sub` が通報者／対象で、`(sender_sub, session_pub, epoch)` が x014c の行と一致し、全フレームの `timestamp_ms` が行の有効期間 ±`:voice_report_clock_skew_seconds`（既定 120 s）内、署名済み `capture_tick` 幅 ≤ 60 s（3000 tick）、窓内で同一 sub の 2 種の `session_pub` も可。`AudioCheckpoint` は署名順で範囲の全数が揃った区間だけ digest を照合（不一致は 422 `checkpoint_digest_mismatch`）、欠番（`seq` の隙間・チェックポイント境界をまたぐものを含む）・全フレーム未提出のチェックポイント・チェックポイントなしは受理するが `integrity` を `verified` にしない（`partial` / `unverifiable`）。検証が**全て通ってから**書く: `voice_reports` を `pending` で挿入 → `put_pending` 墓標 → `World.Moderation.ClipStore`（dev/test はローカル隔離ディレクトリ、prod は private R2 バケットへ `:req` + `:crypto` SigV4・https 必須・新規 Hex 依存なし・公開 assets CAS と完全分離）へ PUT → `accepted` に更新。DB／ストア部分失敗は受付済みと返さず（503）、同じ `(reporter_sub, request_id)`＋同一内容の再試行は再開／同一結果、内容違いは 409 `request_id_conflict`、クローズ済み案件への再試行は 409 `report_closed`（復活させない）。受付の Clip PUT の前に put_pending 墓標を記録し（書けなければオブジェクトを作らず 503）、受理成功で墓標を消す。受付処理中に案件が purge された場合は書いたオブジェクトを削除して 503（孤児を残さない）。DB はメタデータ・オブジェクトキー・`clip_blake3`・統計・帰属スナップショット（IP／ポート／fingerprint なし）のみで音声バイナリは持たない。保持は `:voice_report_retention_days`（既定 180）超過・案件クローズ・1 時間超の `pending` を `World.Moderation.VoiceReportPurger` が **クリップ→行**の順に削除（オブジェクト削除失敗は行を残して次回再試行）。受付中に案件が purge／クローズされ、書いたオブジェクトの削除も失敗した場合は、行が消えても残るオブジェクトキー単位の墓標（`voice_report_clip_tombstones`：キー・粗い理由・試行回数・`revision`・時刻のみ。音声・個人情報なし）を永続化し、同 Purger が削除成功まで再試行する（再墓標化された場合は `revision` で新しい削除義務を消さない）。クリップ取得は HTTP に出さず `mix world.voice_report.fetch REPORT_ID --operator <id> --out <path>`／`close`（release では `bin/world rpc 'World.Release.voice_report_fetch(…)'`／`voice_report_close(…)`）のみで、**取得／クローズごとに `voice_report_access_logs`（operator・report_id・action・時刻）を先に記録**し、記録できなければ返さない（fail-closed）。prod の R2 は `WORLD_VOICE_REPORT_R2_*`（未設定ならストアは fail-closed の `Unconfigured`）と、保存時暗号化・最小権限の確認宣言 `WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK` を要する | 実際の入退室・同席・聴取・発話者／発話時刻の証明（`timestamp_ms` は申告値を発行有効期間で束縛するのみ）；AI 音声認識・自動制裁；欠番の原因・切り出し外の省略・到着順の証明；**E2EE ではない**（検証サービスが添付を読む。運営から復号不能とは称さない）；バケットが実際に非公開・暗号化・最小権限であること（運用チェックリスト・world は検証不能）；アクセス監査行の自動 purge（本波は保持のみ）；purge 後の復元；PUT 前の墓標自体を書けない場合はオブジェクトを作らない（503 :storage_error）。受理 UPDATE 失敗後も put_pending 墓標が残り、開いている所有行が無いとき Purger が回収する。開いている行が所有するキーの墓標は sweep がスキップする；複数ノード間の厳密な単一パージ／SQLite writer 競合時の可用性；Port が起動できない場合の音声付き通報（503・音声なし通報は受理可）；審査結果の利用者通知；Proprietary 隔離ヒューリスティック（pgvector・知覚ハッシュ等は OSS に置かない）。client UI・WAN E2E（201 / `invalid_signature` / `attribution_mismatch`）は [x0154](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md) |
| SceneBudget（x00a2）: scene/overlay CAS 前に entries ≤ 4096・JSON bytes ≤ 1 MiB（protocol Manifest 上限ミラー）。超過 → 413 `scene_budget_exceeded`。**canonical 追記・overlay 追記の双方**で composed（canon ∥ overlay）entries も ≤ 4096 | protobuf Manifest バイト一致；既存汚染行の自動刈り込み |
| client Home「新規ワールド作成」仮 UI でアクセスレベル選択→ create/PUT + 入室（x0037）；Worlds カタログ Join/Host での `room_id` retarget（`ROOM_ID` env・seal/attest・HostSupervisor 再起動 · x007c） | UI デザイン最終化；入室中の途中変更 UI（Leave なしの in-place 昇格）；テンプレ複数；カタログ全件の無制限走査 |
| `GET /.well-known/jwks.json`（Room Token 用） | S2S 連合の本実装 |
| Verifier 波及フック（**x0112** / **P1-2**）: `World.Verifier.verify_ripple/3` → `:world, :ripple_engine`（既定 `DefaultRippleEngine`；常時 `:ok` は `NoopRippleEngine`）。**Save 本番**が `verify_ripple(room_id, :save, %{actor_sub, owner_sub, canonical_despawns})` を呼び、owner 以外の正本 despawn を拒否。RoomSnapshot / 所有権・付与は予約（未配線）。既存の ManifestSeal・schema・サイズ門番は HTTP パス側が正本 | **ライブ Frame / XPBD の物理的正しさ**（Frame Spot-Check は追わない・B 案）。自動 BAN・ホスト計算の再シミュレーション；`:room_snapshot` / `:ownership` / `:grant` の本番結線；Proprietary 波及ヒューリスティック |
| Room API は auth-server Bearer JWT 必須（`sub` を Room Token に転写） | 匿名 Token（既定 OFF。`WORLD_ALLOW_ANON_TOKENS=true` のみ） |
| auth JWKS（`AUTH_JWKS_URL`）によるユーザー JWT 検証。共有キャッシュは失敗時もクールダウン + miss は非同期再取得（x008c；GenServer が HTTP で直列待ちしない）。fetch 後も空なら最大 30s キャップの指数バックオフで能動再取得（#310；`fetch_on_start: false` では初回 miss/refresh が空のまま残したあとから。空のあいだは 401） | auth の revocation 再確認；host 級 soft/hard TTL |
| HostAttestation JWT（`typ=host_attestation` + **`host_generation`**）を host Room Token のみ発行（x0025 / **x003a**）。同一 `host_pub` は generation 維持、鍵変更で bump。発行失敗は 5xx（token 検証失敗は 401） | UGC scene 編集；完全な handoff UX |
| ManifestSeal JWT（`typ=manifest_seal` / `aud=alchemy-manifest-seal` + **`host_generation`**）を host Room Token のみ発行（x0026 / **x0039** / **x003a**）。**DB scene + HostAttestation から canonical blake3 を再計算**し、host 提出 hash と不一致なら 422（署名 oracle 廃止）。`manifest-seal-hash --serve` 常駐 Port プール必須（x0075 / **x008d**；`PartitionSupervisor`；既定は **起動ホスト** `schedulers_online` / `MANIFEST_SEAL_HASH_PARTITIONS`）。`GET /ready` が Repo + Keys + 全 Port を検査（`/health` は liveness のみ・x008b） | UGC scene 編集；host ローカル改変 body への seal；パーティション数超の並列；open 失敗時の `/ready` ゼロ失敗；release ビルドホスト CPU 焼き付き |
| DemoScene（entries + **components（10 箱プロシージャル Box・3x3 AVBD `RigidBody`・s-808、Directional `Light` エンティティ `entity_id=20`・s-810、プロシージャル `QuadMesh` 地面エンティティ `entity_id=21`・s-812）** + loco + **初期 quat/scale**）を Room 作成時に紐付け。`GET …/scene` は **host** Room Token のみ（x0027 / x002c）で応答に **`owner_sub`**（x0098・制御面 Dual 用）+ **composed scene**（x009e packed revision）。**x006d / x0082 / x009d**: `POST …/scene/entries` で mesh 1 件追記（host + **owner/editor**・**`expected_revision` CAS**）。**x007b / x0082 / x009d**: `DELETE …/scene/entries/:entity_id` で mesh 削除（同様の writer 門番・blake3 必須・CAS）。**x009e**: `POST/DELETE …/overlay/entries` は active_host（writer 不要）。競合は **409** `scene_revision_conflict` | guest への scene 配布・フル UGC エディタ・collider scale；user_root / cuboid 削除；overlay→canonical Save；無限再試行 |
| PlaceRead JWT（`typ=place_read` / `aud=alchemy-assets-place-read`）を Room Token + 検証済み `world_seal` で発行（x006b）。scene blake3 は **ManifestSeal 時**固定（**s-814:** `World.PlaceHashes.from_scene/1` が `entries[].blake3` に加え `components[]` 内の `StaticMesh` の `blake3` も収集；`World.AssetUri`＋`Save` 門番が未承認の未知 `blake3` 混入を fail-closed 拒否）。PlaceRead `exp` = **seal 絶対 unix `exp`**＋`touch_until`。期限切れ seal → `seal_expired`。再起動後 re-seal。`extra_blake3` 無効 | JWT 内全 hash 列挙；durable 永続／canonical 再 hydrate；PlaceRead が seal より長生き；退出即時 revoke；client 自動取得 |
| HTTP rate limit（x0071 / **x0084** / **x00d2** / **x010f**）: auth-JWT scope は IP+user（create / token / visibility / **catalog**）；**token / catalog は短窓（10s）→長窓**；host-token scope（`host_seal`=`host_keys`+`manifest_seal` / `host_scene`=`GET scene`+`scene/entries`+**`scene/save`**+overlay entries / `place_read` / **`room_key_epoch`**）は操作別 IP + **claims** `room_id\|jti` で 429（`scene/save` も `:host_scene` 共有・サブリソース別上限なし）。`place_read` 発行と hashes の jti は別 Bearer のため非連動（共有床は IP） | 分散ノード横断カウンタ；発行↔PlaceRead の jti 相関；JWT 署名検証前の jti 真正性；`:host_save` 等のサブリソース別バケット；create / visibility / host-token の短窓 |
| Room per-owner 上限（x0071 / **x0097**）: `max_rooms_per_owner`（既定 32 / `WORLD_MAX_ROOMS_PER_OWNER`）。`room_owner_quotas` 条件付き UPDATE と `rooms` insert を同一 TX — 並行 create でも保有数 ≤ cap。超過は 403 `room_cap_exceeded` | world 全体 Room 総数 / CCU；Room 物理 DELETE（未実装・将来は quota 減算と一体）；pre-x0097 overshoot の自動刈り込み |

## 契約（Room Token）

| Claim | 内容 |
|:---|:---|
| `sub` | auth ユーザー ID（UUID）。匿名時のみ `anon` 等 |
| `room_id` | 部屋 ID（ASCII、`/` なし） |
| `role` | `host` \| `guest`（→ sim/HTTP capability 表は [protocol.md](protocol.md) x002a） |
| `iss` | `alchemy-world` |
| `aud` | `alchemy-room` |
| `exp` | 短命（既定 300 秒） |
| `jti` | UUID |
| `cnf.spk` | Intent 用 Ed25519 `session_pub`（base64url・32B・x003e）。`POST …/tokens` で必須 |

Token **応答 JSON**（JWT 外・同梱）: `wire_cap`（ルーティング）・`room_key` / `room_key_epoch`（x0069 / x007e）・任意 `mtls`（x0066）・host のみ任意 `room_key_prev*`（x007e）。**guest 成功時のみ** `wt_ticket`（短命 JWT）+ `wt_endpoint`（Gateway URI・ticket `aud` と一致・x0155）。host には WT ticket を付けない。Allocation JWT には `room_key` を載せない。WT claim 正本は [`protocol/testdata/wt_ticket/`](../../../protocol/testdata/wt_ticket/)。

検証は host-server が JWKS を取得して行う（転送経路は Zenoh、権威は Token）。bind 時は Intent の `session_pub` と `cnf.spk` の一致が必須（盗聴 JWT だけでは別鍵 bind 不可）。HTTP credential（scene / attest / seal）は **host `role` + `cnf.spk` PoP**（x0081 / x00d4: `x-alchemy-pop-ts` / `x-alchemy-pop-nonce` / `x-alchemy-pop-sig`。署名 `alchemy/pop/v1|METHOD|path|ts|nonce|raw_body`；`{jti,nonce}` は ETS 一回限り・`exp=pop_ts+skew`。盗んだ Token alone → 401。nonce は解放しないため host は毎リクエスト fresh）。

## API（Slice B.5）

### 公開範囲（x0033–x0036）

| 値 | 入場 |
|:---|:---|
| `lan` | LAN 上のみ。Tunnel / 公網 IP は拒否（x0036） |
| `private` | owner のみ |
| `friends` | 確定フレンド（auth S2S） |
| `friends_plus` | Friends ∪ FoF |
| `followers` | owner のフォロワー |
| `followers_plus` | Followers ∪ follow-of-follower |
| `public` | 認証済みなら誰でも（Room 既定・デモ互換） |

| Method | Path | Auth | 内容 |
|:---|:---|:---|:---|
| GET | `/health` | 不要 | 生存確認（liveness・依存非検査） |
| GET | `/ready` | 不要 | 準備確認（Repo + Token.Keys + seal Port プール・x008b / x008d） |
| GET | `/.well-known/jwks.json` | 不要 | Room Token 検証用公開鍵 |
| GET | `/api/v1/rooms` | Bearer（auth JWT） | 見える Room カタログ（`?mine=1` で自分の部屋のみ・x007c；Public は active のみ・x0080；**minor には `adult_social` / `nsfw` を出さない**・x0146） |
| GET | `/api/v1/rooms/:room_id` | Bearer（auth JWT） | 単室セッション要約（`state` / `active_host_sub` / `content_rating`・秘密なし・x0080；minor × 成人レーティングは 403 `content_rating_forbidden`・x0146） |
| POST | `/api/v1/rooms` | Bearer（auth JWT） | Room 作成（任意 `visibility` / **`content_rating`**（x0146・minor は `all_ages` のみ）；初期 `state=dormant`） |
| PUT | `/api/v1/rooms/:room_id/visibility` | Bearer（auth JWT） | owner のみ更新 |
| PUT | `/api/v1/rooms/:room_id/content_rating` | Bearer（auth JWT）+ owner | `content_rating` を stricter な帯へ昇格 + key epoch bump（1 CAS・同一値 no-op・降格 422・x0147） |
| POST | `/api/v1/rooms/:room_id/tokens` | Bearer（auth JWT） | Token 発行（`session_pub` 必須・任意 `csr_pem`→`mtls`・x0066；応答に `wire_cap` / `room_key` / `room_key_epoch`・x0069/x007e；**guest のみ** `wt_ticket` + `wt_endpoint`（`aud` = Gateway URI・`renewable_until > exp`・x0155）；host は active_host / owner-resume・x0080（WT ticket なし）；応答に `content_rating`・**minor × 成人レーティングは 403 `content_rating_forbidden`**・x0146；応答に `allow_p2p`（本波は常時 `false`・x014b）；成功時に接続メタデータ監査行を記録し、記録失敗は 503 `audit_log_unavailable`・x014c） |
| POST | `/api/v1/moderation/voice_reports` | Bearer（auth JWT） | 音声通報受付（クエリ `room_id` / `target_sub` / `reason` / `request_id`・本文は任意の `VoiceReportClip`・201 `{report}`・422 帰属／署名／上限拒否・409 `request_id_conflict`・413 / 408 本文上限・429 / 503 `verification_busy` / `voice_clip_store_unavailable` / `voice_intake_unavailable`・x0153） |
| POST | `/api/v1/rooms/:room_id/handover` | Bearer（auth JWT） | Handover stage A（candidate 記録・prior host 維持 / null → dormant・x00a1 / #445） |
| POST | `/api/v1/rooms/:room_id/handover/accept` | Bearer（auth JWT） | Handover stage B（candidate accept CAS → claimed dormant・x00a1 / #308 / #445） |
| POST | `/api/v1/rooms/:room_id/takeover` | Bearer（auth JWT） | Manual Takeover CAS（dormant / lease 切れ・x0080；minor × 成人レーティングは 403 `content_rating_forbidden`・x0146） |
| POST | `/api/v1/rooms/:room_id/kick` | Bearer（auth JWT）+ owner | 対象 sub を `denied_subs` に追加 + key epoch bump（1 CAS・既 deny は idempotent・x0105）；成功後 `GatewayNotify.revoke`（x015c・best-effort・async HTTP） |
| PUT | `/api/v1/rooms/:room_id/denied` | Bearer（auth JWT）+ owner | `denied_subs` 絶対置換（追加時は同 CAS rotate・縮小は epoch-CAS・x0105）；成功後各 denied sub へ `GatewayNotify.revoke`（x015c） |
| POST | `/api/v1/rooms/:room_id/room_key/rotate` | Bearer（auth JWT）+ owner | Room key epoch bump（手動 revoke・対象なし・x00a0） |
| POST | `/internal/v1/relation_changed` | internal token | auth friendship/follow revoke → social Room ローテ（x00a0 / **x00d7**: `event_id` は **rotate 成功後** に記録・冪等 + `affected_owner_subs`；503/途中失敗は未記録のまま再送可） |
| POST | `/api/v1/rooms/:room_id/host_keys` | Bearer（**host Room Token**）+ PoP（x0081） | HostAttestation 発行（`host_pub` base64url・`host_generation`・x0025 / x003a） |
| POST | `/api/v1/rooms/:room_id/manifest_seal` | Bearer（**host Room Token**）+ PoP（x0081） | ManifestSeal 発行（`revision` + `host_generation` + `manifest_blake3` + `host_attestation`；canonical 照合・x0039 / x003a） |
| GET | `/api/v1/rooms/:room_id/scene` | Bearer（**host Room Token**）+ PoP（x0081） | DemoScene `{ revision, entries, components, locomotion, owner_sub, room_id }`（x0027 / x0098 / s-808） |
| GET | `/api/v1/rooms/:room_id/room_key_epoch` | Bearer（**Room Token**・guest/host・**PoP 不要**） | `{ room_id, room_key_epoch }`（x00d2）。**host role** のみ追加で `denied_subs`（#405・Presence reclaim 用；guest には載せない） |
| POST | `/api/v1/rooms/:room_id/scene/entries` | Bearer（**host Room Token**）+ PoP（x0081）+ **owner/editor**（x009d）+ **SpawnTicket**（x00b5） | canonical mesh 追記 + **packed `expected_revision` CAS**（x006d / x0082 / x009e）。非 writer → 403 `scene_writer_forbidden`；チケット欠落/不正 → 403 |
| DELETE | `/api/v1/rooms/:room_id/scene/entries/:entity_id` | Bearer（**host Room Token**）+ PoP（x0081）+ **owner/editor**（x009d） | canonical mesh 削除 + packed CAS（x007b / x0082 / x009e；blake3 必須） |
| PUT | `/api/v1/rooms/:room_id/eligible_hosts` | Bearer（auth JWT）+ owner | `eligible_host_subs` 置換（x009e；空 = owner-only takeover） |
| POST | `/api/v1/rooms/:room_id/overlay/entries` | Bearer（**host Room Token**）+ PoP（x0081）+ **SpawnTicket**（x00b5） | session_overlay mesh 追記 + **atomic** packed CAS（x009e）。active_host のみ（writer 不要）。チケット必須 |
| DELETE | `/api/v1/rooms/:room_id/overlay/entries/:entity_id` | Bearer（**host Room Token**）+ PoP（x0081） | session_overlay mesh 削除 + atomic packed CAS（x009e） |
| POST | `/api/v1/rooms/:room_id/place_read` | Bearer（**Room Token**） | PlaceRead 発行（`world_seal` 必須・`extra_blake3` 無効・x006b） |
| GET | `/api/v1/rooms/:room_id/place_hashes` | Bearer（**PlaceRead**） | seal 時固定の scene blake3s（x006b） |

host-token / PlaceRead 系は x0084 で操作別 rate limit（超過は **429** + `retry-after`）。

**Web Gateway revoke（x015c / x0162）:** 内部 HTTP 基点は `WORLD_WT_GATEWAY_INTERNAL_URL`（WT `aud` とは別；未設定時の compile 既定は `http://127.0.0.1:7451`）。Gateway `live-wt` が同 URL で `POST /internal/v1/wt/revoke` を loopback 待受（`WT_GATEWAY_INTERNAL_TOKEN`；token 不一致は 401）。listener が無い／到達失敗は警告ログで黙失敗し kick は 200（durable outbox なし）。`:noop` で無効化可。任意 `WORLD_WT_GATEWAY_INTERNAL_TOKEN`（未設定時は `AUTH_INTERNAL_TOKEN` フォールバック；prod では専用 token 推奨）。

## 永続（x0028）

| 項目 | 内容 |
|:---|:---|
| 既定 | AshSqlite。DB ファイルは `priv/data/world_dev.db`（test は `world_test.db`） |
| 上書き | env `WORLD_DATABASE_PATH`（**`MIX_ENV=test` では無視**・x003b；assets CAS 隔離と同型） |
| スキーマ | `rooms(room_id PK, owner_sub, scene JSON, visibility, active_host_sub, state, host_lease_expires_at, timestamps)`；`room_owner_quotas(owner_sub PK, room_count, timestamps)`（x0097）；`connection_audit_logs(id PK, user_id, room_id, room_jti, session_pub_spk, room_key_epoch, client_ip, client_port, content_rating, cert_fingerprint, allocated_at, expires_at)`（x014c・90 日で purge）；`voice_reports(report_id UNIQUE, (reporter_sub, request_id) UNIQUE, target_sub, room_id, reason, status pending/accepted, request_fingerprint, clip_key, clip_blake3, clip_bytes, 統計列, integrity, attribution JSON, created_at, closed_at)` と `voice_report_access_logs(report_id, operator, action, accessed_at)` と `voice_report_clip_tombstones(clip_key UNIQUE, reason, attempts, revision, created_at, last_attempt_at)`（x0153・既定 180 日で purge；クリップ本体は `ClipStore`） |
| Postgres 切替 | 属性は Postgres 互換のみ。運営規模拡大時は `ash_postgres` + `AshPostgres.DataLayer` / `AshPostgres.Repo` に差し替え、`mix ash.codegen` で再生成。API facade（`World.Rooms`）は変えない |
| モジュール分割（x00d6） | `World.Rooms` facade + `Rooms.{Internal,Scene,Lease,RoomKey,Catalog}`。HTTP エラー表は `WorldWeb.FallbackController` に一箇所化（曖昧 domain atom は controller 境界で正規化） |
| 障害 | SQLite / Ash 失敗は `:storage_error` → HTTP 503 `storage_unavailable`（404/422 に潰さない） |
| prod volume | `world_prod_keys` に JWT PEM と SQLite を同居（`/var/lib/world`）。`-v` で両方消える |

## 起動（Docker）

auth-server を先に起動すること（JWKS 参照）。

```bash
cd auth-server && docker compose up -d && cd ..
cd world-server && docker compose up -d
# http://localhost:4003/health
# http://localhost:4003/ready
# AUTH_JWKS_URL 既定: http://host.docker.internal:4002/.well-known/jwks.json
# mix ash.setup が SQLite migrate を実行
```

**prod（x001e / x003b）:** `docker-compose.prod.yml` + `.env.prod`（`.env.prod.example` 参照）。  
`AUTH_INTERNAL_TOKEN`（auth/world 一致）と world の `AUTH_INTERNAL_URL` が必須。検証: `make smoke-prod-compose`（config）/ `SMOKE_PROD_UP=1 make smoke-prod-compose`（`/health`）。

## 関連

- ワイヤ: [protocol.md](protocol.md)（`InputEvent.room_token`）
- 転送: [relay-server.md](relay-server.md)
- 認証ユーザー JWT: [auth-server.md](auth-server.md)
