# Alchemy — プラス点の統合一覧（まとめ / 2026-12-07）

> 第1評価者（[Opus 5.5 詳細](opus/opus-specific-strengths-2026-12-07.md)）と第2評価者（[GPT-6.2 Sol 詳細](gpt/gpt-specific-strengths-2026-12-07.md)）の独立評価を統合。
> 素点は Opus **+553**（継続項目の再掲を含む） / GPT **+96**（検証境界に絞る）。採用は **+122**（ブロック別の表）。
> 採用の方針: GPT の検証済みの基盤点を土台にし、Opus が挙げた**新規**項目で GPT が重ねていないものを加える。Opus の継続項目は再掲せず、GPT の検証済みの点（前回是正の結果を含む）を基盤にした。
> 採点基準は [evaluation.mdc](../../../.cursor/rules/evaluation.mdc) の「採点基準」に従う。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

---

## ブロック別の採用点

| ブロック | Opus（素点） | GPT（素点） | 採用 | 主な内訳 |
|:---|---:|---:|---:|:---|
| 運営側コア — auth-server | +33 | +11 | **+13** | ID・トークン寿命・規約の同意と JWT 寿命の束縛・配送 outbox・公開／認証必須／S2S の分離（GPT +11 基盤）＋ 年齢区分導出（+1）・資格情報の二段 RL（+1） |
| 運営側コア — assets-server | +43 | +11 | **+11** | CAS・Quota 予約・所有者参照の分離、読取根拠の分離、Spatial VCS 内容アドレス、軽量検疫の境界（GPT 基盤） |
| 運営側コア — world-server | +86 | +16 | **+19** | ManifestSeal の正本再計算・所有者剥奪の原子化・可視性と年齢区分の分離・音声通報 API・接続監査（GPT 基盤）＋ 音声 P2P 判定の 1 か所化（+1）・`denied_subs` の host 限定配布（+1）・Verifier の B 案改名（+1） |
| 共通契約 — protocol | +53 | +9 | **+10** | 配布の独立・入力ゲート・音声ワイヤの検証文脈（GPT 基盤）＋ 通報クリップ境界パーサの Port 分離（+1） |
| 共通契約 — shared-sim | +21 | +8 | **+8** | SparseSet・LBVH・シミュレーション列と公開ビューの分離（GPT 基盤。#504 の修正は加点しない） |
| ホスト端末 — host-server | +67 | +9 | **+11** | セッション束縛・60/30Hz 分離・鍵失効と配信回復（GPT 基盤）＋ Inspector の揮発スクラブ（+1）・kick 後の追い出しモジュール（+1） |
| ホスト端末 — client/app・HostSupervisor | +89 | +14 | **+23** | 親子プロセス・Desktop/XR 差・音声ミュート門番・出力喪失（GPT 基盤）＋ 音声 DSP 安全コア（+3）・RAM リング（+2）・遮蔽（+2）・XR フレームコアとエミュレータ（+2） |
| 転送・公開エッジ — relay | +27 | +8 | **+9** | LAN/WAN 分離・Allocation の別プロセス証明書発行（GPT 基盤）＋ 音声 ACL の厳密な族（+1） |
| 横断評価 | +134 | +10 | **+18** | WAN 検証（音声 E2E の 5 シナリオを含む）・セットアップ・観測・信頼境界（GPT 基盤 +10）＋ outbox 滞留ゲージ（+1）・Sheet→Arena 計測（+1）・ホットパス無確保テスト（+1）・署名ベクタ（+1）・テスト規模（+1）・音声安全帯の 4 層一貫（+2）・現行地図（+1） |
| **合計** | **+553** | **+96** | **+122** | 素点（Opus・GPT）と採用の合計 |

> 横断の Opus 素点 +134 は、テスト +43 / 可観測 +13 / エラー +9 / 保守 +14 / DX +10 / セキュリティ +18 / 全体設計 +27 の合計。GPT の横断は「テスト・DX・運用・保守」を一つにまとめているため、採用は GPT 基盤に Opus の新規項目を足す形にした。

---

## 運営側コア

### auth-server — アイデンティティ SSoT

- **ID 正本と資格情報の寿命を分離（Argon2id・RS256・refresh の族失効）** `+3`（GPT）
  > 各サービスは検証済み `sub` を識別子とし、アカウント DB を共有しない。Refresh の交換は行をロックし、再利用猶予外では族を失効させる。
  > 対象ファイル: `auth-server/lib/auth/password.ex:9-34`、`auth-server/lib/auth/token.ex:24-58,80-98,161-185`、`auth-server/lib/auth/accounts.ex:205-245,480-500`

- **規約の提示版・同意記録・資格情報の交換が一体** `+3`（GPT）
  > `accept_tos` は提示版を取り違えず、User 行ロック・既存 JTI 確認・同意・旧トークン失効をまとめ、新 JWT の寿命を提示 JWT に束縛する。古い版の保持者も再同意 API に到達できる。Opus が挙げた「再同意の JWT 上限」（`token.ex` L17-20, L54-74）も同じ仕組みのため、ここに含めて二重には計上しない。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex`（L122-195）, `auth-server/lib/auth/token.ex`（L54-74）, `auth-server/lib/auth/tos.ex`

- **申告 `birthday` から `age_tier` を導出し、claim 欠落を拒否（申告ベースと明記）** `+1`（Opus 新規）
  > 登録時のみ受け付け、後から `adult` に書き換える経路が無い。保証表に「申告であり実年齢は証明しない」を明記（`auth-server.md` L17）。
  > 対象ファイル: `auth-server/lib/auth/accounts/age_tier.ex`, `auth-server/lib/auth/accounts/validations/minimum_age.ex`

- **資格情報系ルートの短窓・長窓の二段 RL** `+1`（Opus 新規）
  > 短窓を先に消費し、通ったときだけ長窓へ進む（`plugs/rate_limit.ex` L85-104）。総量制限だけでは防げない 1 秒の総当たりを別に止める。
  > 対象ファイル: `auth-server/lib/auth_web/plugs/rate_limit.ex`, `auth-server/lib/auth/rate_limit.ex`

- **関係失効を耐障害配送に載せる（outbox・SKIP LOCKED・後退付き再試行）** `+3`（GPT）
  > 関係変更と配送待ち行を DB に残し、タイマーを 1 本に固定（x0111）。滞留を知らせるゲージも出す（Opus 新規・+1 は 横断の可観測性に計上）。配送は at-least-once 前提。
  > 対象ファイル: `auth-server/lib/auth/world_notify/outbox.ex`, `auth-server/lib/auth/world_notify/dispatcher.ex`（L52-95, L109-155）

- **公開／認証必須／S2S を HTTP で分離** `+2`（GPT）
  > 資格情報操作には IP と操作対象ごとの流量制御を置き、認証失敗の扱いと生存・準備状態も分ける。

### assets-server — CAS・Quota・公開権限

- **可変の所有者参照を不可変 CAS と分離（予約 → put → 確定）** `+3`（GPT）
  > `used + reserved` の制約を DB 更新に入れ、I/O をトランザクション外に出す。同一所有者・同一ハッシュは重複課金せず、失敗時に共有 CAS の bytes を消さない。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex`（L145-204, L226-324, L593-621）

- **所有権・配置読取・リポジトリ閲覧を別の読取根拠にする** `+3`（GPT）
  > S3 の短命 302 と local の配信は同じ権限判定を通る。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex`（L490-552）, `assets-server/lib/assets/place_read.ex`

- **Spatial VCS の実装済みスライスが内容アドレスを保つ** `+3`（GPT）
  > 内容アドレスの Tree／Commit と可変 ref を分離し、PushGate と読取索引を持つ。Origin Cert の存在を、購入権や fork の完成とは数えない。
  > 対象ファイル: `assets-server/lib/assets/vcs.ex`, `assets-server/lib/assets/vcs/push_gate.ex`, `assets-server/lib/assets/vcs/cert.ex`

- **回収と軽量検疫の境界が明確（Behaviour・Proprietary を持たない）** `+2`（GPT）
  > 予約回収と孤児 GC を別処理にし、検疫は注入可能な Behaviour と軽量実装に閉じる。知覚ハッシュや類似度の判定を OSS に持ち込まない。
  > 対象ファイル: `assets-server/lib/assets/quota/reserved_reaper.ex`, `assets-server/lib/assets/quarantine/worker.ex`

### world-server — 案内・正本・監査

- **ManifestSeal を正本で再計算する** `+4`（GPT）
  > 検証済み host Token・PoP・attestation を確認したうえで、DB シーンから revision と BLAKE3 を照合する。ホストの要求をそのまま署名しない。ライブ計算の正しさは主張しない点も良い。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex`（L969-1000）, `world-server/lib/world/verifier.ex`

- **所有者とライブホストを切り離して原子的に剥奪（kick の deny + rotate 1 CAS）** `+3`（GPT）
  > 拒否リスト・鍵世代・候補・lease／overlay を同じ更新に入れ、renew・ensure・role 認可が deny を再確認する。発行済み JWT の即時失効とは混同しない。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`（L300-349）, `world-server/lib/world/rooms/lease.ex`（L162-245）

- **部屋の可視性・年齢区分・規約を発行時に別々に判定（コンテンツレーティングは 1 述語）** `+3`（GPT）
  > 規約を部屋の存在に触る前に、レーティングを可視性確認後に判定する。拒否済みユーザーや権限外ロールも署名前に落とす。匿名既定 OFF と本人 `sub` を前提とし、申告年齢は真の年齢の証明ではない（`room_controller.ex` L239-267, L345-385）。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex`, `world-server/lib/world/content_rating.ex`, `world-server/lib/world_web/router.ex`

- **音声通報 API を「検証してから保存」「受付済み = 永続化済み」「冪等」「署名と発行台帳で帰属」の順で実装** `+4`（GPT・両者の最大項目）
  > 検証と境界パースを最初の書き込みより前に走らせ、拒否したものは何も残さない。`pending` 挿入 → put → `accepted` の順で、途中失敗を accepted と返さない。送信者は world の発行台帳と Ed25519 署名の両方で帰属を検証する。未信頼バイトは別バイナリの Port で境界パースする（`voice_reports.ex` L5-28, `voice_report_verifier.ex` L1-27）。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex`, `world-server/lib/world/moderation/voice_report_verifier.ex`, `world-server/lib/world/moderation/voice_report_port.ex`

- **接続監査は発行事実に限定し、書込前に資格情報を返さない** `+2`（GPT）
  > 列リストが閉じており、音声・チャット・鍵・生 JWT は構造的に入らない。帰属列と詳細列（IP 等）で参照 API を分け、書けなければ `/tokens` は 503（`connection_audit_log.ex` L5-17, `room_controller.ex` L117-118）。
  > 対象ファイル: `world-server/lib/world/audit/connection_audit_log.ex`, `world-server/lib/world/audit/connection_log_purger.ex`

- **音声 P2P の可否を `VoiceRouting.allow_p2p/1` 1 か所に集め、本波では定数 `false`** `+1`（Opus 新規）
  > 純関数・I/O なし。存在しない経路のための判定ロジックを先に書かず、呼び出し側を変えずに中身だけ差し替えられる。
  > 対象ファイル: `world-server/lib/world/voice_routing.ex`

- **Verifier を `RippleEngine`（波及操作の検証フック）に改名し、文書の期待を B 案に揃えた** `+1`（Opus 新規）
  > `verify_ripple/3` は `:world, :ripple_engine`（既定 Noop）を解決するだけ。「ライブ Frame の正しさは追わない」と moduledoc に書き、LICENSE・README・overview も同じ表現にした（`verifier.ex` L5-25）。
  > 対象ファイル: `world-server/lib/world/verifier.ex`, `world-server/lib/world/verifier/`

- **host-role の Token にだけ `denied_subs` を返し、guest には kick 対象を配らない** `+1`（Opus 新規）
  > `show_room_key_epoch/2`（`room_controller.ex` L157-183）。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex`

---

## 共通契約層

### protocol — ワイヤ正本

- **描画・配置・入力・参加者状態の契約を独立配布（PROTOCOL_PIN・CAS 参照・f64 空間量）** `+3`（GPT）
  > Manifest は CAS ハッシュ参照で、アセット本体を持たない。Frame は f64 の空間量と差分。
  > 対象ファイル: `protocol/src/lib.rs`（L101, L525-605）, `protocol/proto/render_frame.proto`, `protocol/proto/scene_manifest.proto`

- **外部入力の byte・件数ゲートと用途別の署名境界** `+3`（GPT）
  > デコード予算、用途別 AEAD、署名に重なるフィールドの分離。異種メッセージを同じ有効な暗号文として扱わない試験がある。
  > 対象ファイル: `protocol/src/decode_limits.rs`, `protocol/src/wire_aead.rs`, `protocol/src/wire_crypto.rs`

- **音声ワイヤ: 固定バイナリ配置の canonical bytes に Ed25519 署名（ドメイン分離・文脈を署名に入れる・受信はアロケーションなし）** `+3`（GPT・両者一致の音声基盤）
  > `alchemy/audio/v1|` と `alchemy/audio-ckpt/v1|` でドメインを分ける。`room_id`・`sender_sub`・`session_pub`・`epoch` は署名対象に入り、付け替えで壊れる。受信は再利用バッファで、無確保をテストで固定（`protocol/tests/audio_hot_path_alloc.rs`）。
  > 対象ファイル: `protocol/src/audio_wire.rs`, `protocol/proto/audio.proto`

- **音声通報クリップの境界パーサを Port 専用バイナリに切り出した（3 段の上限）** `+1`（Opus 新規）
  > `voice-report-intake` が未信頼バイトを Protobuf で直接読まない。
  > 対象ファイル: `protocol/src/voice_report_intake.rs`, `protocol/src/bin/voice_report_intake.rs`

### shared-sim — 配置・ホットパス

- **ID 最大値のメモリ費用と走査の連続性を切り分ける（SparseSet は HashMap 索引＋ dense pack）** `+3`（GPT）
  > 入れ替え削除時に移動先索引を直し、高い ID が確保サイズを支配しない回帰テストがある。#504 の修正自体は加点していない。
  > 対象ファイル: `client/shared-sim/src/scene_store/sparse_set.rs`

- **フラット LBVH の再構築と refit の使い分け** `+3`（GPT）
  > Morton ソートと再利用 scratch。トポロジーが有効なときだけ refit し、失敗時に木を壊さないテストがある。
  > 対象ファイル: `client/shared-sim/src/spatial.rs`（L131-171, L220-366）

- **シミュレーション列と版付きの公開ビューを分離** `+2`（GPT）
  > EpochSheet を物理の列として扱い、公開時の再利用を試験する。移行期の同期費用は残る（W7）。
  > 対象ファイル: `client/shared-sim/src/tape.rs`（L258-329）

---

## ホストユーザー端末

### host-server — 参加・実行・配信

- **セッション確立時に資格情報を束縛し、常時経路は署名と順序で評価** `+3`（GPT）
  > JWKS による Room Token の検証、入力の有限値ゲート、Leave・liveliness・TTL による解放を分離する。
  > 対象ファイル: `client/host-server/src/main.rs`（L138-153, L265-350）, `client/host-server/src/host_loop.rs`（L628-780）

- **60Hz 物理と 30Hz 公開を別責務にする** `+3`（GPT）
  > 現行は固定 60／30Hz。encode と Zenoh put は別スレッド。20／30／60Hz の選択機能は加点していない。
  > 対象ファイル: `client/host-server/src/host_loop.rs`（L29-38, L402-422）, `client/host-server/src/network_worker/coordinator.rs`

- **鍵の失効と差分配信の再開を設計に含める** `+3`（GPT）
  > 資格情報の期限に従って出力を止め、最新 Manifest と前回送出済みの差分基準を使い分ける。セル／LOD の回復経路を持つ。
  > 対象ファイル: `client/host-server/src/host_loop.rs`（L45-70, L86-107）

- **Inspector の POS スクラブを揮発レーンに分離（最新値のみ・200 ms TTL・確定編集とは別レーン）** `+1`（Opus 新規）
  > 連続値を確定編集のレーンに流さず、確定は既存の SetField に任せる。
  > 対象ファイル: `client/host-server/src/scrub.rs`, `protocol/proto/scrub.proto`

- **kick 対象の host が Presence 回収・Intent 削除・鍵同期の強制を 1 モジュールで行う** `+1`（Opus 新規）
  > epoch probe と IPC の 2 経路。「JWT TTL 内の即時失効はしない」を非保証に書く。
  > 対象ファイル: `client/host-server/src/kick_evict.rs`

### client/app・HostSupervisor — 端末体験と故障隔離

- **Join は子ホストを伴わず、運営時のみプロセスを管理（Job Object・親死シグナル・短命 JWT のみ子へ）** `+3`（GPT）
  > 親から子へ渡すのは短命 access JWT のみで、refresh token の正本は渡さない。
  > 対象ファイル: `client/app/src/host_supervisor.rs`（L1-38, L242-446）

- **描画の正本・見た目の予測・アセット失敗を分離** `+3`（GPT）
  > 閲覧用 CAS は上限内で受け、BLAKE3 一致後にデコード。失敗はプレースホルダへ隔離する。
  > 対象ファイル: `client/app/src/assets_fetch.rs`（L30-88）, `client/app/src/owned_prediction.rs`

- **Desktop／XR 差を入力と実行面に閉じ、秘密欄を OS 注入から分ける** `+3`（GPT）
  > 共通の入力計画が秘密欄を直接書込みに限定し、一般文字の注入だけ前景 HWND を確認する。
  > 対象ファイル: `client/app/src/system_ui/keyboard_sink.rs`（L28-65, L73-104）, `client/app/src/surface/desktop/ime_bridge_win.rs`

- **音声のミュートを入口と再生引渡しで守る（Fast Discard → 予算 → AEAD → 署名 → replay → ミュート再確認）** `+3`（GPT）
  > ミュート切替済みフレームの再流入をテストで固定する。
  > 対象ファイル: `client/voice-bus/src/audio_rx.rs`（L663-800, L1270-1384）

- **出力喪失を可視化し、音声だけを自律復旧する（後退上限・安定判定）** `+2`（GPT）
  > 喪失と一時エラーを区別し、入力喪失は送信承認を迂回して再開しない。
  > 対象ファイル: `client/voice-bus/src/audio.rs`（L350-480, L495-594）

- **`alchemy-audio-core`: 外部依存ゼロ・unsafe 禁止の Pure Rust DSP 安全コア（ハードリミッタ・NaN ゼロ化・AGC/VAD/DTX・遮蔽）** `+3`（Opus 新規）
  > 1 ファイル 1 保証で分け、`tests/hot_path_no_alloc.rs` で `push` / `pop_into` / `process` / `mix_frame` の無確保を固定する。「サンプル値は抑えるが、音圧や聴覚安全は保証しない」の線引きも正確。
  > 対象ファイル: `client/audio-core/src/lib.rs`（L1-22）

- **`alchemy-voice-clip`: 通報用の直近 60 秒を RAM のみで保持（I/O API なし・明示的な短命ドラフト）** `+2`（Opus 新規）
  > 保持は受信側の単調時計、上限でメモリを縛り、Leave・Drop で解放する。「常時録音」ではなく、ユーザーが明示したときだけ証拠になる。
  > 対象ファイル: `client/voice-clip/src/lib.rs`, `client/app/src/voice_report.rs`

- **非フレンドへのパーソナルスペース遮蔽（未成年は無効化不可・位置不明は接触扱い）** `+2`（Opus 新規）
  > 純関数・無確保。未成年は強制 ON。位置が不明・非有限なら「遠い」ではなく「接触」として扱う。
  > 対象ファイル: `client/audio-core/src/shield.rs`, `client/app/src/personal_space.rs`

- **XR のフレームロジックを OpenXR 非依存のコアに切り出し、HMD 無しのエミュレータを feature で用意** `+2`（Opus 新規）
  > `surface/xr/core.rs` が 1 フレーム分の判断を決める。XR の回帰を実機頼みにしない土台。
  > 対象ファイル: `client/app/src/surface/xr/`, `client/app/Cargo.toml`（`xr-emulator`）

---

## 転送・公開エッジ

### relay-server・relay-agent・edge

- **LAN と WAN を別構成にし、Zenoh に JWT を持たせない** `+3`（GPT）
  > WAN は mTLS と CN ごとの default deny。参加者単位の真正性やルーム鍵の責務はリレーに持たせない。
  > 対象ファイル: `relay-server/config.wan.json5`

- **互換 Agent が Allocation と証明書を別プロセスで担当（JTI 予約・CN を権限として使わない）** `+3`（GPT）
  > JWKS と `aud`・`relay_id` を検証し、署名前に JTI を予約する。
  > 対象ファイル: `relay-agent/src/lib.rs`（L480-536, L746-814）

- **公開 HTTP の ingress と拠点内 S2S を切り分ける（Tunnel テンプレートの 404 面）** `+2`（GPT）
  > Tunnel の反映・DNS・WAF は未検証。テンプレートと prod Compose の loopback バインドは検査済み。
  > 対象ファイル: `edge/cloudflared/config.yml.example`

- **音声だけを host／guest 対称の put・subscribe にし、許可を `…/audio/*` の厳密な族に限る** `+1`（Opus 新規）
  > CN 単位 ACL の限界（sub セグメントの偽装）を設定コメントで認め、権威は署名だと明記している。
  > 対象ファイル: `relay-server/config.wan.json5`（L15-16, L227-238）

---

## 横断評価層

### テスト戦略

- **WAN の検証がタグだけでなく配送結果を観察する（LOD 双方向・EditProposal 配送・不正 EditCommit の拒否・音声の 5 シナリオ）** `+4`（GPT）
  > 静的タグ検査と実際の probe は違う保証として分けている。音声は本番と同じ voice-bus のヘッドレスプローブで「聞こえる・詐称は BadSig・未成年は P2P 不可と監査行・通報 201／改ざん 422・ミュートは Fast Discard」の 5 シナリオを固定する（Opus 新規の音声 E2E もこの +4 に含める）。
  > 対象ファイル: `client/trust/src/bin/trust-probe.rs`（L1094-1437）, `client/voice-e2e-probe/src/main.rs`, `.scripts/smoke-compose-wan-e2e.sh`, `.scripts/smoke-voice-wan-e2e.sh`

- **音声系クレートと protocol の受信経路に「ホットパスでアロケーションしない」テスト** `+1`（Opus 新規）
  > `client/*/tests/hot_path_no_alloc.rs` と `protocol/tests/audio_hot_path_alloc.rs`。

- **Rust 生成の音声署名ベクタを OTP `:crypto` で検証（言語をまたぐ canonical bytes 契約）** `+1`（Opus 新規）
  > 改ざんで署名が壊れることまで確認する。ただしベクタの参照パスは W5 として減点。
  > 対象ファイル: `world-server/test/world/audio_wire_vector_test.exs`

- **テスト規模の伸び（client 1113→1712・world 250→437・auth 143→200・protocol 125→165）** `+1`（Opus 新規）
  > 音声系だけで約 300 件増えた。

### 可観測性

- **relation outbox の滞留（pending 件数・最古の経過・最大試行回数）を loopback gauge に出す** `+1`（Opus 新規）
  > `dispatcher.ex` L123-134。運用者が世界の長時間停止に気づける。
- **Sheet→Arena の写しコストを別カウンタで測る** `+1`（Opus 新規）
  > `sim/mod.rs` L32-33, L202-208。移行期の二重化のコストを数字で追える。

### 運用・DX・配布（GPT 基盤）

- **WAN 配送の観察・ローカル CI の単一入口・Windows 配布の自動化** `+2`（GPT）
  > `.scripts/ci.sh` に入口を揃え、CI 専用ボリュームで auth・world の開発コンテナとの交差を減らす。全コマンドが緑だったという加点ではない。
  > 対象ファイル: `.scripts/ci.sh`, `.github/workflows/windows-release.yml`

- **運用観測と公開トラフィックの分離（loopback メトリクス・高カーディナリティを避ける）** `+2`（GPT）
  > 公開 `/health` と診断ポートを分ける。
  > 対象ファイル: `auth-server/lib/auth/world_notify/dispatcher.ex`, `world-server/lib/world/metrics/server.ex`

### プロジェクト全体設計

- **信頼境界の非保証と前回の是正の対応（Spot-Check の撤回・kick・outbox の表と実コードの一致）** `+2`（GPT）
  > 仮想的な Spot-Check を保証から取り下げ、設計表と実コードの両方を更新した。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`（L12-40, L83-92, L136-143）

- **音声安全帯 6 スライス（x0149〜x0154）を同日に保証表へ反映（未成年保護を auth・world・relay・client の 4 層で一貫）** `+2`（Opus 新規）
  > trust-boundary・world-server.md・client.md・auth-server.md に反映され、前回の「新しい門番を足したのに正本が漏れる」が今回は起きていない。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`, `world-server.md`, `client.md`, `auth-server.md`

- **目標設計（overview）とは別に、コード実態だけを描く「現行コード地図」を作った** `+1`（Opus 新規）
  > 目標と現状を別文書に分けたのは良い判断。ただし音声帯が未反映（W8）。
  > 対象ファイル: `.workspace/0_doc/architecture/current/`

---

**強み採用合計: +122点**（素点 Opus +553 / GPT +96 のいずれも未調整の合算ではない）
