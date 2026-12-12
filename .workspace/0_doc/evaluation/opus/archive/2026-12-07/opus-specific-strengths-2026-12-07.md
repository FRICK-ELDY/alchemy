# Alchemy — プラス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-07）

> 評価対象コミット: `85d06e2`（当時の fix/497 の HEAD。現在の `main` `5194ee1` と同一ツリー）。前回（自系統）`1e4937e` から 282 コミット。
> 前回からの継続項目は「継続」として当日コードで存在を確認したうえで点を据え置き、同じ根拠での再加点はしない。今回新たに確認した設計は「新規」と付記する。前回の減点を塞いだだけの修正（Dispatcher の単一タイマー・kick × active host・despawn 補償・XR キーボードの前景確認・lod / edit E2E・CI ボリューム・trust-boundary 行）は加点しない。
> 第2評価者（`gpt/`）の文書と当日まとめ系は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

| ブロック | 観点 | 小計 | 前回 |
|:---|:---|---:|---:|
| 運営側コア | auth-server | +33 | +29 |
| 運営側コア | assets-server | +43 | +43 |
| 運営側コア | world-server | +86 | +74 |
| 共通契約 | protocol/ | +53 | +49 |
| 共通契約 | client/shared-sim | +21 | +21 |
| ホスト端末 | client/host-server | +67 | +65 |
| ホスト端末 | client/app（音声クレート・HostSupervisor 含む） | +89 | +74 |
| ホスト端末 | launcher/ | 対象外（退役） | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent | +27 | +26 |
| 横断 | テスト戦略 | +43 | +37 |
| 横断 | 可観測性 | +13 | +11 |
| 横断 | エラーハンドリング | +9 | +9 |
| 横断 | 変更容易性・保守性 | +14 | +14 |
| 横断 | 開発者体験（DX） | +10 | +10 |
| 横断 | セキュリティ・配布可能性 | +18 | +18 |
| 横断 | プロジェクト全体設計 | +27 | +24 |
| | **合計** | **+553** | **+504** |

---

## 技術評価層 — 運営側コア

### auth-server（アイデンティティ SSoT）

- **Refresh Token のファミリー回転・再利用検知、RS256 + `kid` + 検証鍵ローテ、多軸 RL・列挙 / タイミング対策・S2S 内部トークンの prod fail-closed、durable relation outbox と 2 hop 影響 owner 計算（継続）** `+29`
  > 前回の +8 / +18 / +2 / +1 を据え置き。当日 auth 200 tests（前回 143）が 0 failures。x0111 で Dispatcher は `timer_ref` 1 本 + `:kick` 別メッセージになり、「kick 100 回でもタイマー 1 本」のテスト（`world_notify_test.exs` L215-227）が入ったが、前回減点の修正なので加点しない（滞留メトリクスは可観測性で加点）。
  > 対象ファイル: `auth-server/lib/auth/`, `auth-server/lib/auth_web/`

- **ToS 版ゲートを「auth は同意済み版を JWT に載せるだけ・world が要求版と照合」に分け、再同意で発行し直す access JWT は提示 JWT の `exp` を超えない（延長・複製なし）ようにした（新規・x014a）** `+2`
  > `Auth.Token.generate/2` の `:max_exp` は「再同意の差し替えでセッションを延ばせない」ための上限で、`cap_ttl/3` は `min(now + ttl, max_exp)` を取り、上限が `now` 以下なら 1 秒の床を作らず `{:error, :token_expired}` を返す（`token.ex` L17-20, L54-74）。床を作ると秒境界で差し替えを繰り返して期限を前へ歩かせられる、という攻撃をコメントで名指しして塞いでいる。検証側は `tos_version` の**存在**だけを要求し、古さは見ない（古い版の保持者も再同意 API に到達できるように・L162-167）。world 側の照合は次項。規約更新を「全員のセッションを即失効」にも「誰も再同意しない」にも倒さない、責務の切り方が正しい。
  > 対象ファイル: `auth-server/lib/auth/token.ex`, `auth-server/lib/auth/tos.ex`, `auth-server/lib/auth/accounts/changes/stamp_tos_agreement.ex`

- **申告 `birthday` から JWT `age_tier`（`minor` / `adult`）を導出し、13 歳未満の登録を拒否、検証時は claim の欠落を拒否する（新規・x0145）** `+1`
  > 導出は暦年の到達判定 1 つ（`age_tier.ex` L44-52）で、閏日生まれの扱いまで明記。`birthday` は登録時のみ受け付け（`user.ex` L41-44, L87）、後から自己申告で `adult` に書き換える経路が無い。`AgeTier.valid_claim?/1` で値を、`ensure_age_tier/1` で存在を検証する（`token.ex` L122, L158-161）。「申告ベースで実年齢は証明しない」を保証表に明記（`auth-server.md` L17）。
  > 対象ファイル: `auth-server/lib/auth/accounts/age_tier.ex`, `auth-server/lib/auth/accounts/validations/minimum_age.ex`

- **資格情報系の全ルートに短窓（バースト）+ 長窓の二段 RL を、軸ごとの任意設定として足した（新規・x010f）** `+1`
  > `:short` がある軸は短窓を先に消費し、通ったときだけ長窓へ進む（`plugs/rate_limit.ex` L85-104）。login / register / refresh / resend / forgot / reset / verify の 15 バケットが対称に揃う（`rate_limit.ex` L9-35）。総量制限だけでは防げない 1 秒間の総当たりを別に止める、一般的だが抜けやすい層。
  > 対象ファイル: `auth-server/lib/auth_web/plugs/rate_limit.ex`, `auth-server/lib/auth/rate_limit.ex`

### assets-server（CAS・Quota・門番）

- **CAS の access 剥離と GET 門番、Quota 予約 → CAS put → 確定、検疫 Behaviour、BLAKE3 Port プール、メタ / バイナリ分離と s3 302、Origin Cert v2、Spatial VCS push、SpawnTicket、重い書き込みだけの二軸 RL + PushGate（継続）** `+43`
  > 前回の +41 / +2 を据え置き。当日 assets 251 tests（前回 249）が CI 初回から通過。同期間の変更は #357（JWKS URL の env 汚染隔離）と #365（SpawnTicket 鍵パス）の修正のみ。
  > 対象ファイル: `assets-server/lib/assets/`, `assets-server/lib/assets_web/`

### world-server（案内所・門番・監査）

- **ManifestSeal・短命 mTLS・HostAttestation・Ed25519 PoP・Room 鍵 epoch・canonical revision CAS・HostDelegation・handover 二段 CAS・kick 拒否リスト（deny + rotate 1 CAS）・relation 冪等消費・overlay revision の単調リセット ほか（継続）** `+74`
  > 前回の +51 / +19 / +2 / +1 / +1 を据え置き。当日 world 437 tests（前回 250）のうち、コンテナ外パスに依存する 3 件を除き全件通過（weaknesses 参照）。x010e の「kick 対象が active host なら同 CAS で dormant + lease / claim / overlay クリア、`renew_host_lease` / `ensure_active_host` / `authorize_host_role` も deny 再確認」（`room_key.ex` L88-131, L312-347、`lease.ex` L76-84, L162-184）は前回減点の修正なので加点しない。
  > 対象ファイル: `world-server/lib/world/`, `world-server/lib/world_web/`

- **音声通報 API を「検証してから保存」「受付済み = 永続化済み」「`(reporter_sub, request_id)` 冪等」「署名と発行台帳で送信者を帰属」「隔離ストアへのアクセスは監査行を書いてから」の 5 原則で実装した（新規・x0153）** `+4`
  > `VoiceReports.submit/1` は、検証（`VoiceReportVerifier`）と境界パース（`VoiceReportPort`）を最初の書き込みより前に走らせ、拒否した通報は何も残さない。クリップ付きは `pending` で挿入 → `ClipStore.put` → `accepted` へ反転の順で、途中失敗は決して accepted と返さず、同じ `request_id` と同じ内容の再送で再開、`purge/1` が 1 時間後に `pending` を回収する（`voice_reports.ex` L5-28）。オペレーターが閉じた通報は再送で蘇らない。
  > 帰属は「通報者と対象が同じ `room_key_epoch` の Room Token を重なる期間に持っていた」ことを world 自身の発行台帳だけで確かめ、各フレームの `(sender_sub, session_pub, epoch)` が台帳の行と一致し、宣言時刻がその有効期間（±120 秒）に入り、Ed25519 署名が通ることを全部要求する（`voice_report_verifier.ex` L1-27）。署名検証の前にストリーム数・フレーム数・`capture_tick` 幅（≤ 60 秒）で上限を掛け、検証は `VerifySlots` で並列数を制限する。チェックポイントのダイジェスト不一致は拒否、欠落は `:partial` / `:unverifiable` と明示し `:verified` を名乗らない。
  > 未信頼のクライアントバイトは OTP で直接デコードせず、別バイナリ `voice-report-intake --serve` の Port（`{:packet, 4}`・パーティション数で並列制限・タイムアウトで閉じて遅延再起動・バイナリ欠落でも起動は止めない）に渡す（`voice_report_port.ex` L1-20）。R2 への保存は新規 Hex 依存を避けて SigV4 を `:crypto` だけで実装し、AWS 公式の S3 例で署名値まで一致を固定した（`sig_v4_test.exs` L1-60）。
  > VRChat / Discord の通報は「運営が受け取った音声を信じる」しかないが、ここでは通報者が対象の声をでっち上げることも、他人の鍵で詐称することも、署名と発行台帳の両方で弾ける。ホストを信頼しない（台帳は world のもの・署名は送信者のもの）前提とも一致する。プロダクションのモデレーション基盤と比べても遜色ない。
  > 対象ファイル: `world-server/lib/world/moderation/`, `world-server/lib/world_web/controllers/voice_report_controller.ex`, `protocol/src/voice_report_intake.rs`

- **接続監査ログを「Room Token 発行時のメタデータだけ・閉じた列リスト・帰属列と詳細列（IP / port / 証明書指紋）の参照 API 分離・書けなければ資格情報を返さない」で設計した（新規・x014c）** `+2`
  > `record/1` は列リストが閉じており余分なキーは捨てる。音声・チャット・`room_key`・生 JWT は構造的に入らない（`connection_audit_log.ex` L5-11）。`list_issuances*` と `report_snapshot/1` は帰属列だけを返し、IP 等は `list_with_network_meta/4` だけが触れる（L15-17）。保存に失敗したら `/tokens` は資格情報を返さず 503（fail-closed・L12-13、`room_controller.ex` L117-118）。purge はバッチで SQLite の writer を長く握らない。非保証欄には「発行は在室の証明ではない」「逆プロキシ越しの port は nil」「`allow_anon_tokens` 時の `user_id` は自己申告」まで書いてある。上の通報検証の土台として正しく働いている。
  > 対象ファイル: `world-server/lib/world/audit/connection_audit_log.ex`, `world-server/lib/world/audit/connection_log_purger.ex`

- **部屋のコンテンツレーティング（`all_ages` / `adult_social` / `nsfw`）を 1 つの述語で全入口に掛け、昇格は一方向・鍵ローテ同梱にした（新規・x0146 / x0147）** `+2`
  > `ContentRating.authorize/2` は `age_tier` が `"adult"` 以外なら `all_ages` だけを許す fail-closed の述語（`content_rating.ex` L54-73）。world 側の `AgeTier.from_claims/1` は claim の欠落・不正・匿名をすべて `"minor"` に落とす（`world/age_tier.ex` L14-16）。カタログ（SQL 除外）・Token / Allocation・show・takeover・handover / accept・create が同じ述語を使い、show は visibility ACL の**後**に掛けて「見えない部屋のレーティングを未成年に漏らさない」順序まで考えている（`room_controller.ex` L186-197）。作成時は 422 / 409 より先に 403 を返す（L213-221）。昇格（x0147）は stricter 方向だけ・同じ epoch CAS で鍵を回すので、旧鍵での受信が新規発行側から閉じる（`room_key.ex` L18-22）。
  > 対象ファイル: `world-server/lib/world/content_rating.ex`, `world-server/lib/world/age_tier.ex`, `world-server/lib/world_web/controllers/room_controller.ex`

- **world 側の ToS 照合を「要求版が未設定・不正なら全員拒否（誤設定で開かない）」「匿名は `allow_anon_tokens` のときだけ」にした（新規・x014a）** `+1`
  > `TosVersion.authorize/1`（`tos_version.ex` L8-45）。比較は順序ではなく完全一致で、公開順（auth → world）を trust-boundary に書いている。設定漏れで門が開く典型的な事故を構造的に避けている。
  > 対象ファイル: `world-server/lib/world/tos_version.ex`

- **音声 P2P の可否を `World.VoiceRouting.allow_p2p/1` 1 か所に集め、P2P トランスポートが無い本波は入力に関わらず定数 `false` にした（新規・x014b）** `+1`
  > 純関数・I/O なし・S2S 照会なしで、`/tokens` の失敗点や遅延を増やさない（`voice_routing.ex` L1-23）。「存在しない経路のための判定ロジックを先に書かない」「呼び出し側は変えずに後で中身だけ差し替える」という線引きが良い。
  > 対象ファイル: `world-server/lib/world/voice_routing.ex`

- **Verifier を `RippleEngine`（波及操作の検証フック）に改名・再定義し、`LICENSE` / README / overview の Spot-Check 期待を B 案に揃えた（新規・x0112）** `+1`
  > 前回提案の実装。`World.Verifier.verify_ripple/3` は `:world, :ripple_engine`（既定 Noop）を解決するだけで、「ライブ Frame の正しさは追わない」「本番の呼び出し元はまだ無い（注入点のみ）」を moduledoc に書いた（`verifier.ex` L5-25、`ripple_engine.ex` L1-35）。`LICENSE` L28・README L225・overview L117 / L201 も同じ表現。コードと文書と商用境界の期待を同時に下ろした。
  > 対象ファイル: `world-server/lib/world/verifier.ex`, `world-server/lib/world/verifier/`

- **host-role の Room Token にだけ `room_key_epoch` 応答で `denied_subs` を返し、guest には kick 対象を配らない（新規・#405）** `+1`
  > `show_room_key_epoch/2`（`room_controller.ex` L157-183）。active host は ≈3 秒の epoch probe で Presence を回収できる一方、誰が kick されたかは参加者全体へ漏れない。host 側は次項の `kick_evict.rs`。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex`

---

## 技術評価層 — 共通契約層

### protocol/（ワイヤ契約 SSoT）

- **Room 鍵 AEAD v2・制御面署名の canonical bytes・HTTP PoP・decode 上限 / 単調ゲート / チャネル責務 / 配送クラス・`PROTOCOL_PIN` 運用・Spatial Interest キー体系・`sim_state` / `edit` proto・POS SetField ほか（継続）** `+49`
  > 前回の +48 / +1 を据え置き。当日 protocol 165 tests（前回 125）通過、`protoc` スキーマコンパイルも通過。
  > 対象ファイル: `protocol/src/`, `protocol/proto/`

- **音声ワイヤ契約: Protobuf 再エンコードではなく固定バイナリ配置の canonical bytes に Ed25519 署名し、フレームとチェックポイントのドメインを分け、受信経路をアロケーションなしで通す（新規・x0149）** `+3`
  > `alchemy/audio/v1|` と `alchemy/audio-ckpt/v1|` のドメイン分離で、片方の署名がもう片方として通らない（`audio_wire.rs` L1-14, L45-48）。`room_id` / `sender_sub` / `session_pub` / `epoch` はワイヤに載せずに署名対象へ入れるので、別部屋・別 epoch・別鍵への付け替えで署名が壊れる。チェックポイントは seq 順のフレーム canonical bytes の BLAKE3 で、全フレームが揃ったときだけ監査可能と明記（L22-26）。受信は `open_audio_envelope_into`（再利用バッファ）→ 借用ビューの decode → キャッシュ済み公開鍵で検証 → ダイジェスト更新までアロケーションなしで、`tests/audio_hot_path_alloc.rs` で固定（L15-20）。フレームあたりのオーバーヘッド上限（現実的 128 B・最悪 144 B）もテストで固定。Rust で生成したベクタを OTP `:crypto` で検証するテストが world 側にある（テスト戦略で加点）。ゼロコピー原則を音声のホットパスで実際に守った。
  > 対象ファイル: `protocol/src/audio_wire.rs`, `protocol/proto/audio.proto`, `protocol/src/decode_limits.rs`

- **音声通報クリップの境界パーサを、バイト上限・アロケーションなしの件数事前走査・デコード後の上限検査の 3 段で `voice-report-intake` バイナリに切り出した（新規・x0153）** `+1`
  > `decode_voice_report_clip_checked` を Port 専用バイナリから使い、world は未信頼バイトを Protobuf で直接読まない（`voice_report_port.ex` L9-11、`protocol/src/bin/voice_report_intake.rs`）。ManifestSeal の Port と同型だがバイナリ・信頼面・パケット上限を分けている。
  > 対象ファイル: `protocol/src/voice_report_intake.rs`, `protocol/src/bin/voice_report_intake.rs`

### client/shared-sim

- **SoA `EpochSheet` と Flat LBVH（O(n) + refit）、Scene Store（Kleppmann 型循環拒否・未来時計拒否）、Sim Arena 3 面 SoA、op_chain ドメイン分離 ほか（継続）** `+21`
  > 据え置き。当日 shared-sim 238 tests（+2 ignored は時間計測）通過。#504 で `SparseSet` を「id 添字の配列」から「`HashMap` 索引 + dense pack」に変え、4 エンティティのシーンで ~1 GiB を確保していた不具合を閉じた（`sparse_set.rs` L1-8）。不具合修正なので加点しない。
  > 対象ファイル: `client/shared-sim/src/`

---

## 技術評価層 — ホストユーザー端末

### client/host-server（Untrusted 計算ホスト）

- **credential / network / inventory worker 分離、Intent セッション表と Presence 三重解放、JWKS SWR・入力ゲート順・Token 厳格検証、決定的 edit レーン、Spatial Interest、live edit の SceneStore ファサード、cell keyframe ほか（継続）** `+65`
  > 据え置き。当日 host-server 316 tests（lib 100 + bin 216）通過。x0110 の despawn preflight + 補償（`live_edit.rs` L46-49, L681-719、`host_loop.rs` L557-598、`sim/mod.rs` L1743 のテスト）は前回減点の修正なので加点しない。
  > 対象ファイル: `client/host-server/src/`

- **Inspector の POS スクラブを揮発レーン `…/scrub` に分け、AEAD + session Ed25519 + Session 束縛、最新値のみ・200 ms TTL・Grab 中は破棄で、SoftLease / CRDT / `…/edit` には一切触れないようにした（新規・x012a）** `+1`
  > `scrub.rs` L1-6。ドラッグ中の連続値を確定編集のレーンに流さず、確定は既存の SetField に任せる。Resonite の「ドラッグ中はローカル値・離したら同期」と同じ考えを、署名付きの別レーンで実装した。
  > 対象ファイル: `client/host-server/src/scrub.rs`, `protocol/proto/scrub.proto`

- **kick 対象を知った host が Presence 回収・Intent セッション削除・RL バケット破棄・鍵同期の強制までを 1 モジュールで行う（新規・#405）** `+1`
  > `kick_evict.rs` L1-10。epoch probe とローカル IPC の 2 経路、deny 中の bind / Intent は捨てる。「JWT TTL 内の即時失効はしない（Token 発行側で 403）」を非保証に書いている。
  > 対象ファイル: `client/host-server/src/kick_evict.rs`

### client/app（体感・描画・UI・音声エンドポイント）

- **検証失敗 discard・明示 Leave・`client/trust` 共有・署名チェーン・HostSupervisor・OS vault・KeyStale 無停止・Spatial Interest client 側・`ui-core` / `ui-text`・PendingLocalOps ほか（継続）** `+74`
  > 据え置き。当日 app 765 tests（前回 503）通過。x010d の XR キーボード（秘密フィールドは SendInput を使わない純関数 `plan_keyboard_event`・`foreground_allows_inject` による前景 HWND 照合・`inject_key` の注入直前確認）は前回減点の修正なので加点しない。
  > 対象ファイル: `client/app/src/`

- **`alchemy-audio-core` を「外部依存ゼロ・unsafe 禁止・ホットパスはアロケーション / ロック / I/O なし・最終出力は有限かつリミッタ天井以下」の Pure Rust DSP 安全コアにした（新規・x014e）** `+3`
  > ハードリミッタ（-1 dBFS・NaN / Inf をゼロ化）、ピアごとの順序付きジッタバッファ、VAD + ノイズゲート + AGC + DTX、距離減衰 + パン、パーソナルスペース遮蔽、ランプ付きミキサを 1 ファイル 1 保証で分けた（`audio-core/src/lib.rs` L1-22）。`tests/hot_path_no_alloc.rs` で `push` / `pop_into` / `process` / `mix_frame` の無確保を固定。「デジタルのサンプル値だけを抑え、実際の音圧や聴覚安全は保証しない」と非保証の線も正確。VR SNS で最も多い「爆音」被害を、受信側の最終段で構造的に止める。
  > 対象ファイル: `client/audio-core/src/`

- **`alchemy-audio-io`: cpal コールバックは事前確保リングでの変換・リサンプル・移送だけ（ロック・確保・ブロック・パニックなし）、障害は種類別に分類、再生側の一時エラーは喪失と区別して 1 Hz 走査で停止検出、ハード無しは Null バックエンドへ（新規・x0150 / #497）** `+2`
  > `cpal_backend.rs` L1-29。入力は任意チャネル / レートを mono 48 kHz に、出力は stereo 48 kHz からデバイス配置へ。`PermissionDenied` / `Busy` / `NotFound` 等の分類と、キャプチャのイベント後は送信ゲートが自動再開しない（再承認が要る）設計。#497 で「一時エラーで無音のまま」を、喪失と区別したうえで WARN と自動再オープンに直した。Opus はこのクレートからだけ使う（依存の局所化）。
  > 対象ファイル: `client/audio-io/src/`

- **`alchemy-voice-bus`: 受信門番を「キー式形状・自エコー → Fast Discard（ミュート / ブロック / 範囲外を AEAD より前に破棄）→ 予算 → AEAD → Ed25519 → replay → ミュート再確認」の順にし、GUI から切り出して E2E プローブと同じコードを走らせる（新規・x0151 / x0154）** `+3`
  > `voice-bus/src/lib.rs` L1-26。GUI・部屋・HTTP を知らず、鍵・Presence・署名は `VoiceEnv` から受け取る。指紋（世代）が変わったら全ストリームを捨ててから新世代を受け入れ、解放したストリームは墓石で遅延重複を弾き、ミュート時はキュー済み音声も撤回する（`audio_rx.rs` L534-633）。ミュートしたのに相手の声が続く・他人の鍵で詐称してミュートを回避する・Leave 後に古い声が鳴る、という音声 SNS の典型事故をすべて門番の順序で潰している。E2E がテスト専用の再実装ではなく本番と同じ門番を通る点も重要。
  > 対象ファイル: `client/voice-bus/src/`

- **通報用の直近 60 秒クリップを RAM のみ・I/O API なし・受信側の単調時計で保持し、明示的な短命ドラフトを経てだけ切り出す。送信 UI は冪等な非同期送信（新規・x014f / x0154）** `+2`
  > `voice-clip/src/lib.rs` L1-21。保持は送信者の `timestamp_ms` ではなく自分の到着時計に従い、上限でメモリを縛り、Leave / サインアウト / Drop で解放する。切り出しは `(sender_sub, session_pub, epoch)` ごとの署名文脈を保ったまま `VoiceReportClip` にする。送信 UI は request_id 冪等・ドラフト TTL ゲート・宛先表示の強化まで 4 回のレビューで詰めた（`voice_report.rs`）。「常時録音して運営に送る」型にせず、ユーザーが明示したときだけ証拠になる線引きがプライバシー上も正しい。
  > 対象ファイル: `client/voice-clip/src/`, `client/app/src/voice_report.rs`, `client/app/src/system_ui/report_ui.rs`

- **非フレンドへのパーソナルスペース遮蔽を音声とアバター不透明度で同じ方針にし、未成年は無効化できない・位置不明は「接触」扱いの fail-closed にした（新規・x0152）** `+2`
  > `shield.rs` は純関数・無確保で、未成年は強制 ON・閾値下限と減衰の床に上限（L1-17）。`personal_space.rs` は host 権威の world table で `user_root` 間距離を測り、ポーズが無い・非有限・同一 id なら「遠い」ではなく「接触」として扱う（L1-14）。FriendCache は TTL と世代トークンで fail-closed。ブロックしたピアは完全に非表示、ミュートは音声のみ。VRChat の Personal Space / Safety System に相当する機能を、年齢区分と結んで既定安全側に倒している。
  > 対象ファイル: `client/audio-core/src/shield.rs`, `client/app/src/personal_space.rs`, `client/voice-bus/src/friend_cache.rs`

- **XR のフレームロジックを OpenXR 型の現れないバックエンド非依存コアに切り出し、HMD 無しで XR セッションを再現するエミュレータ（Linux bot 経路）を feature で用意した（新規・x011c / x0120〜x0122）** `+2`
  > `surface/xr/core.rs` L1-7 は `XrInputSample` から Dash / Context / レーザー平滑 / Grab / Intent / 旋回を 1 フレーム分決める。`xr-emulator` feature（`client/app/Cargo.toml`）はテスターと Linux bot が XR 経路を手元で通すためのもの。XR の回帰を実機頼みにしない土台で、Godot の XR ツールキットのエミュレーション層に相当する。
  > 対象ファイル: `client/app/src/surface/xr/`, `.workspace/0_doc/architecture/xr-emulator-draft.md`

- **Dash のクローム（バー・タブ・フロートシェル）を `ui-core` 側へ移し、接続プロファイルは表示名 + 4 エンドポイントだけで秘密を持たない（新規・#465 / x0128）** `+1`
  > `ConnectionProfile` は refresh / vault の秘密を決して持たない（`operator_prefs.rs` L80-96）。UI テーマ群（x0130〜x0143）は見た目の作業が中心なので、ここでは層の移動とプロファイルの秘密分離だけを評価した。Custom 接続の平文既定は weaknesses で -2。
  > 対象ファイル: `client/ui-core/src/`, `client/app/src/operator_prefs.rs`

---

## 技術評価層 — 転送・公開エッジ

### relay-server / edge / relay-agent

- **zenohd ACL の非対称化・WAN の TLS + mTLS + deny + role CN・relay-agent の CSR 専用と主体別 throughput・Tunnel 手順・`zenoh-connect` 共通化 ほか（継続）** `+26`
  > 据え置き。当日 relay-agent は 32 tests 中 31 通過（1 件はローカル OpenSSL 3.2 の環境要因・GitHub Actions では 32 通過）。
  > 対象ファイル: `relay-server/`, `relay-agent/`, `edge/`

- **音声だけを例外的に host / guest 対称の put + subscribe にし、許可を `…/audio/*` の厳密な族に限った（`room/**`・`audio/**` は禁止）（新規・x014d）** `+1`
  > `config.wan.json5` L15-16, L227-238。CN 単位の ACL ではキーの sub セグメントを偽装できることを設定コメント自身が認め、権威は署名（Presence の `session_pub`）だと明記している。ACL に過剰な期待をさせない書き方。
  > 対象ファイル: `relay-server/config.wan.json5`, `relay-server/config.wan.e2e.json5`

---

## 横断評価層

### テスト戦略

- **WAN 実 host E2E、cargo-fuzz、ヘルメティック Compose E2E、adversarial / 汚染隔離 / 否定系 / 共有ベクタ、新ワイヤ E2E（cell / sim_state / SpawnTicket）ほか（継続）** `+37`
  > 据え置き。前回 -1 の lod / edit 未検査と ACL 突合の CI 未配線は x0113 で閉じた（`trust-probe.rs` L1089-1297 に lod 正系・guest put 不達・guest EditProposal 到達・偽 EditCommit 破棄、`e2e-compose.yml` L91, L134 で突合スクリプト実行）が、減点の修正なので加点しない。
  > 対象ファイル: `.scripts/`, `.github/workflows/`, `client/trust/src/bin/trust-probe.rs`

- **音声の WAN E2E を、本番と同じ voice-bus を使うヘッドレスプローブで「聞こえる・詐称は BadSig・未成年は P2P 不可と監査行・通報は 201 / 改ざんと未発行鍵は 422・ミュートは Fast Discard」の 5 シナリオで固定した（新規・x0154 Phase 2a）** `+3`
  > `voice-e2e-probe/src/main.rs` L1-23。実 mTLS zenohd + world + auth を相手に、送信 → Relay → 受信門番 → 通報リング → スピーカまで通し、詐称・改ざん・未発行鍵の否定系を同じ実行で確かめる。スモークスクリプトは world の `connection_audit_logs` まで照合する（`.scripts/smoke-voice-wan-e2e.sh`、`check-wan-acl-e2e-coverage.sh` L85-90）。GitHub Actions の E2E Compose は当日 main で success。音声の安全機能をここまで E2E で縛っている同種 OSS は見当たらない。
  > 対象ファイル: `client/voice-e2e-probe/src/main.rs`, `.scripts/smoke-voice-wan-e2e.sh`, `.scripts/smoke-compose-wan-e2e.sh`

- **音声系 4 クレートと protocol の受信経路に「ホットパスでアロケーションしない」統合テストを置いた（新規・x014e〜x0151）** `+1`
  > `audio-core` / `audio-io` / `voice-clip` / `voice-bus` の各 `tests/hot_path_no_alloc.rs` と `protocol/tests/audio_hot_path_alloc.rs`。リアルタイム音声の前提（コールバックで確保しない）を宣言だけでなくテストで守っている。
  > 対象ファイル: `client/*/tests/hot_path_no_alloc.rs`, `protocol/tests/audio_hot_path_alloc.rs`

- **Rust が生成した音声署名ベクタを OTP `:crypto` で検証し、言語をまたぐ canonical bytes 契約を固定した（新規・x0149）** `+1`
  > `audio_wire_vector_test.exs` L1-5。改ざん（epoch / seq / 最終 payload バイト）で署名が壊れること、ドメインが分かれていることまで確かめる。ただしベクタの参照パスがコンテナで解決できない件は weaknesses で -1。
  > 対象ファイル: `world-server/test/world/audio_wire_vector_test.exs`, `protocol/testdata/audio/`

- **テスト規模の伸び: client workspace 1113 → 1712・world 250 → 437・auth 143 → 200・protocol 125 → 165・assets 249 → 251・shared 30 → 34（格上げ）** `+1`
  > client workspace の内訳は app 765・host-server 316・shared-sim 238（+2 ignored）・audio-io 118・voice-bus 73・audio-core 68・voice-clip 39・ui-core 30・trust 21・ui-text 19・zenoh-connect 17・vcs-store 7・e2e-probe 1。新しい音声系だけで約 300 件。
  > 対象ファイル: `client/`, 各サービス `test/`

### 可観測性

- **6 プロセスの loopback Prometheus・`jti` 相関・auth 構造化ログ・host 周期カウンタ・3 サービスの `/ready`・host tick 計測（継続）** `+11`
  > 据え置き。

- **relation outbox の滞留（pending 件数・最古の次回試行までの経過・最大試行回数）を drain ごとに loopback gauge へ出す（新規・x0111）** `+1`
  > 前回提案の実装。`dispatcher.ex` L123-134。world の長時間停止を運用者が気づける。
  > 対象ファイル: `auth-server/lib/auth/world_notify/dispatcher.ex`, `auth-server/lib/auth/metrics.ex`

- **Sheet → Arena の写しコストを全 tick 壁時計と別のカウンタ（実行有無・µs・行数）で出す（新規・x0116）** `+1`
  > `sim/mod.rs` L32-33, L202-208、`main.rs` L1428-1430。移行期の二重化のコストを数字で追えるようにした。
  > 対象ファイル: `client/host-server/src/sim/mod.rs`, `client/host-server/src/metrics.rs`

### エラーハンドリング

- **anyhow + context / タグ付きタプル・ストレージ障害と不存在の分離・CAS 失敗の意味別ステータス・`FallbackController` の表・edit reject 理由と tip 非巻戻し（継続）** `+9`
  > 据え置き。新エラー（`:content_rating_forbidden` / `:tos_reconsent_required` / `:audit_log_failed`）も `FallbackController` の表と controller の許可リストに 1 行ずつ入った（`room_controller.ex` L100-119、`fallback_controller.ex` L43）。

### 変更容易性・保守性

- **モジュールごとの Guarantees / Non-guarantees・`shared/alchemy_*` 共有・shared-sim 単一正本・protocol ゲート・`undocumented_unsafe_blocks = "deny"`・依存追加の承認日記録（継続）** `+14`
  > 据え置き。新クレート 5 つ（audio-core / audio-io / voice-clip / voice-bus / voice-e2e-probe）すべてが冒頭に「1 ファイル 1 保証」のモジュール表と保証 / 非保証を持ち、`cpal` / `opus` の追加は人の承認日とライセンス・ビルド要件を `client/Cargo.toml` に記録した。

### 開発者体験（DX）

- **README → compose → cargo run、`ci.sh` 単一入口、relay-agent / shared を含む `ci.sh all`（継続）** `+10`
  > 据え置き。前回 -1 の auth / world の開発用ボリューム共有は x0114 で CI 専用ボリューム + `mix clean --deps` に揃った（`ci.sh` L81-91, L134-143）。当日 auth / world の失敗は別原因（総合レポート参照）。前提ツールの記載遅れは weaknesses で -1。

### セキュリティ・配布可能性

- **Untrusted host 前提の信頼チェーン・依存脆弱性管理と入口防御・Windows ZIP 自動化・loopback IPC・`forbid(unsafe_code)` の CI 強制（継続）** `+18`
  > 据え置き。音声系の新クレートも `#![forbid(unsafe_code)]`。Windows ZIP は `-p host-server -p client` でビルドし、voice-bus の `test-support` feature がワークスペース統合で配布物に入らないことを確認した（`pack-windows-zip.ps1` L69、`voice-bus/src/lib.rs` L14-17）。当日の `hex.audit` が新アドバイザリを検出してゲートとして機能したことも確認した。

### プロジェクト全体設計

- **自己改善サイクル・trust-boundary の継続保守・保証表とコードの一致・4 階層マルチライセンス・launcher 退役・Spot-Check 断念と三層の信頼境界（継続）** `+24`
  > 据え置き。前回自系統マイナス 9 件のうち 7 件がコード上で閉じ、2 件が部分解消（総合レポートの回帰表）。

- **音声安全帯を x0149〜x0154 の 6 スライス（ワイヤ契約 → auth ToS → world 経路門番・監査ログ → relay ACL → client DSP / リング / Opus / バス → 遮蔽 UI → 通報 API / UI → WAN E2E）に分け、各スライスの保証 / 非保証を同日に trust-boundary・world-server.md・client.md・auth-server.md の正本へ反映した（新規）** `+2`
  > trust-boundary に x014b / x0151 / x0153 / 音声キー族の行（L60, L87, L89-90, L148-150）、world-server.md に x014b / x0153（L29-31, L87）、client.md に x0151 / x0152（L33-34）、auth-server.md に x0145 / x014a（L17-18）。前回の弱点だった「新しい門番を足したのに横断の正本が漏れる」が、今回の大型機能では起きていない。未成年保護を auth（申告 → claim）・world（入口ゲート・P2P 不可・監査）・relay（ACL）・client（遮蔽・ミュート・通報）の 4 層で一貫させた構成は、個人プロジェクトとしては異例。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`, `.workspace/0_doc/architecture/world-server.md`, `.workspace/0_doc/architecture/client.md`, `.workspace/0_doc/architecture/auth-server.md`

- **目標設計（`overview.md`）とは別に、コード実態だけを L0〜L3 の粒度で描く「現行コード地図」を作った（新規・#467）** `+1`
  > `architecture/current/` の README と 01〜12（リポジトリ地図・実行時フロー・各サービス / クレート）。目標と現状を別文書に分けたのは、評価観点にある「目標のみの項目を減点しない」運用とも噛み合う良い判断。ただし作成後に入った音声帯がまったく反映されていない件は weaknesses で -1。
  > 対象ファイル: `.workspace/0_doc/architecture/current/`
