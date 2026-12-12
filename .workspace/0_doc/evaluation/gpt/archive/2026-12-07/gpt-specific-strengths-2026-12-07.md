# Alchemy 第2評価者 — 具体的な強み（2026-12-07）

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている |
| +2 | 業界の一般的なベストプラクティスに沿う |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る |
| +4 | 当該設計がプロダクションレベルの OSS と比べて遜色ない |
| +5 | 同クラスの個人プロジェクトでは見ないほど卓越している |

## 運営側コア

### auth-server — アカウント・トークン・HTTP 境界

- **ID 正本と資格情報の寿命を分離** `+3`
  > パスワードは Argon2id、access JWT は RS256。Refresh の交換では行をロックし、再利用猶予外ではファミリーを失効させる。World・Assets がアカウント DB を共有する設計ではなく、検証した `sub` を各サービスの識別子にする。auth の access 失効照会と下流の JWT TTL は別契約。
  > 対象ファイル: `auth-server/lib/auth/password.ex:9-34`、`auth-server/lib/auth/token.ex:24-58,80-98,161-185`、`auth-server/lib/auth/accounts.ex:205-245,480-500`

- **規約の提示版・同意記録・資格情報の交換が一体** `+3`
  > `accept_tos` は提示版を取り違えず、User 行ロック・既存 JTI 確認・同意・旧トークン失効をまとめ、新 JWT の寿命を提示 JWT に束縛する。規約 UI を経由してもセッション権限の延長を導入しない。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex:122-195`、`auth-server/lib/auth/token.ex:59-74`

- **関係失効を耐障害配送に載せる** `+3`
  > 関係の変更と配送待ち行を DB に残し、配送側は `SKIP LOCKED` と後退付き再試行。x0111 は即時起床と定期ポーリングを分け、タイマーが増えない。World 側の重複適用防止と、滞留を知らせるゲージまで含む。ただし配送は at-least-once 前提。
  > 対象ファイル: `auth-server/lib/auth/social.ex`、`auth-server/lib/auth/world_notify/outbox.ex:73-110`、`auth-server/lib/auth/world_notify/dispatcher.ex:52-95,109-155`

- **公開／認証必須／S2S を HTTP で分離** `+2`
  > ルーティングのパイプラインを分け、資格情報操作には IP と操作対象ごとの流量制御を置く。認証失敗の扱いと、アプリの生存・鍵や DB の準備状態も分ける。
  > 対象ファイル: `auth-server/lib/auth_web/router.ex`、`auth-server/lib/auth_web/controllers/auth_controller.ex`、`auth-server/lib/auth_web/plugs/rate_limit.ex`、`auth-server/lib/auth/ready.ex`

### assets-server — CAS・Quota・公開権限

- **可変の所有者参照を不可変 CAS と分離** `+3`
  > `used + reserved` の制約を DB 更新自体に入れ、I/O をトランザクション外に出し、確定時に `used` へ振り替える。同一所有者・同一ハッシュを重複課金せず、異なる所有者には個別の参照と権限を作る。失敗時に共有 CAS の bytes を消さない。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:145-204,226-324,593-621`

- **所有権・配置読取・リポジトリ閲覧を別の読取根拠にする** `+3`
  > CAS の存在とアクセス根拠を別に判定してから backend に渡す。S3 の短命 302 と local の octet-stream／nosniff は同じ権限判定を通る。404 と 403 の区別は仕様であり、存在の秘匿までは保証しない。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:490-552`、`assets-server/lib/assets/place_read.ex`、`assets-server/lib/assets_web/controllers/blob_controller.ex:29-67`

- **Spatial VCS の実装済みスライスが内容アドレスを保つ** `+3`
  > 内容アドレスの Tree／Commit と可変 ref を分離し、PushGate と読取索引を用意する。Origin Cert があることを、マーケット購入権・fork／PR の完成とは数えない。
  > 対象ファイル: `assets-server/lib/assets/vcs.ex`、`assets-server/lib/assets/vcs/push.ex`、`assets-server/lib/assets/vcs/push_gate.ex`、`assets-server/lib/assets/vcs/cert.ex`

- **回収と軽量検疫の境界が明確** `+2`
  > 予約回収と孤児 GC を別処理に置き、検疫は注入可能な Behaviour と軽量実装に閉じる。OSS が知覚ハッシュや類似度の Proprietary 判定を持つ必要がない。
  > 対象ファイル: `assets-server/lib/assets/quota/reserved_reaper.ex`、`assets-server/lib/assets/cas/orphan_gc.ex`、`assets-server/lib/assets/quarantine/worker.ex`、`assets-server/lib/assets/quarantine/header_check_worker.ex`

### world-server — 案内・正本・監査

- **ManifestSeal を正本で再計算する** `+4`
  > 検証済み host Room Token・PoP・現ホストと attestation を確認した上で、DB シーンから revision と BLAKE3 を照合する。ホストの要求をそのまま署名しない。永続配布の出所を証明し、ライブ計算の正しさは主張しない点が良い。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex:969-1000`、`world-server/lib/world/verifier.ex:1-25`

- **所有者とライブホストを切り離して原子的に剥奪できる** `+3`
  > 候補／claim／live を区別し、kick 時は拒否リスト・鍵世代・該当候補・lease／overlay を同じ更新に入れる。旧トークンによるホスト操作は門番で止める。発行済み JWT 全体の即時失効と混同しない。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex:300-349`、`world-server/lib/world/rooms/lease.ex:162-245,844-868`、`world-server/test/world_web/controllers/room_controller_test.exs:3188-3245`

- **部屋の可視性・年齢区分・規約を発行時に別々に判定** `+3`
  > 規約を部屋の存在に触る前に、レーティングを可視性確認後に判定する。拒否済みユーザーや権限外ロールも署名前に落とす。匿名既定 OFF と本人 `sub` を前提とし、申告年齢は真の年齢の証明ではない。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex:239-267,345-385`、`world-server/lib/world/content_rating.ex`、`world-server/lib/world_web/router.ex`

- **任意の音声通報を独立した検証境界にした** `+4`
  > 本文読み込み・解析・検証並列数に上限を分け、添付を発行記録と署名で照合する。欠落を完全性の証明にせず、証拠は公開 CAS から隔離する。通常の保存失敗で受付済みと返さず、同一内容の再送を扱う設計を評価した。実バケット運用・削除の例外分岐は別評価。
  > 対象ファイル: `world-server/lib/world_web/voice_report_body.ex`、`world-server/lib/world/moderation/voice_report_verifier.ex:147-225`、`world-server/lib/world/moderation/voice_reports.ex:79-115,230-241,379-439`、`world-server/lib/world/moderation/clip_store.ex`

- **接続監査は発行事実に限定し、書込前に資格情報を返さない** `+2`
  > 鍵・生 JWT・会話を記録せず、発行した Room Token の時刻と公開鍵を関連付ける。監査が失敗すると発行情報を返さない。通報用の写しにはクライアント IP を含めない。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex:360-444`、`world-server/lib/world/audit/connection_audit_log.ex:138-168`

**小計: +38 / -0 = 38点**（auth +11、assets +11、world +16）

## 共通契約・シミュレーション

### protocol — ワイヤ正本と入力境界

- **描画・配置・入力・参加者状態の契約を独立配布** `+3`
  > 親直下の crate が `PROTOCOL_PIN` とキー構成を定義する。Manifest は CAS ハッシュ参照、Frame は f64 空間量と差分で、アセット本体を持たない。ID とキー式の検証を共通型の近くに保つ。
  > 対象ファイル: `protocol/src/lib.rs:101,525-605,695-848,1050-1072`、`protocol/proto/render_frame.proto:11-56`、`protocol/proto/scene_manifest.proto:13-59`

- **外部入力の byte／件数ゲートと用途別の署名境界** `+3`
  > デコード予算、用途別 AEAD、および署名に重なるフィールドを分離する。異種メッセージを同じ有効な暗号文として扱わない試験があり、候補経路の入力を protobuf 所有型へ無条件に展開しない。
  > 対象ファイル: `protocol/src/decode_limits.rs`、`protocol/src/wire_aead.rs:483-542`、`protocol/src/wire_crypto.rs:60-103,170-190`、`protocol/tests`

- **音声ワイヤが検証コンテキストと証拠の連鎖を明示** `+3`
  > `AudioFrameView` は借用のままゲートでき、チェックポイントとは用途を分け、コンテキストを署名材料に入れる。過大入力・改ざん・署名済み文脈外の再利用を同じ処理で曖昧にしない。
  > 対象ファイル: `protocol/src/audio_wire.rs:197-224,319-386,409-512,608-646,926-945,1053-1069`

### shared-sim — 配置・ホットパス

- **ID 最大値のメモリ費用と走査の連続性を切り分ける** `+3`
  > `SparseSet` は `HashMap<EntityId, u32>` で索引し、密な配列で走査する。入れ替え削除時に移動先索引を直し、高い ID が allocation サイズを支配しない回帰テストがある。ハッシュ表を走査の正本にしない。
  > 対象ファイル: `client/shared-sim/src/scene_store/sparse_set.rs:30-39,95-151,253-291,329-343`

- **フラット LBVH を再構築／refit で使い分ける** `+3`
  > Morton ソートと再利用 scratch、トポロジーが有効なときだけ bounds を refit。重なり検査が全組走査から外れ、失敗時に木を壊さないテストもある。密に全て重なる場面の組数自体や実時間 SLA は保証しない。
  > 対象ファイル: `client/shared-sim/src/spatial.rs:131-171,220-366,958-978,1034-1140`

- **シミュレーション列と版付きの公開ビューを分離** `+2`
  > EpochSheet を物理の列として扱い、公開時の再利用を試験する。編集構造・制約の状態を素朴なワイヤ構造体に直接押し込まない。バックエンド移行で増えた状態同期の費用は残る。
  > 対象ファイル: `client/shared-sim/src/tape.rs:258-329`、`client/host-server/src/sim/epoch.rs`、`client/host-server/src/sim/mod.rs:194-209,542-571`

**小計: +17 / -0 = 17点**（protocol +9、shared-sim +8）

## ホストユーザー端末

### host-server — 参加・実行・配信

- **セッション確立時に資格情報を束縛し、常時経路は署名と順序を評価** `+3`
  > JWKS を用いる Room Token バインド、入力の有限値ゲート、Leave／liveliness／TTL による再利用を分離。ネットワークから受けた浮動値を正本の物理へ直接流さない。
  > 対象ファイル: `client/host-server/src/main.rs:138-153,265-350`、`client/host-server/src/host_loop.rs:628-780`、`client/host-server/src/session.rs`

- **60Hz 物理と 30Hz 公開を別責務にする** `+3`
  > 現行は固定 60／30Hz。別スレッドで encode／Zenoh put を実行し、公開ハブは frame／presence／manifest を区別する。物理 tick 上に待ち時間のある配信を置かない。20／30／60Hz の選択機能はこの加点に含まない。
  > 対象ファイル: `client/host-server/src/host_loop.rs:29-38,402-422`、`client/host-server/src/network_worker/coordinator.rs:67-135`、`client/host-server/src/network_worker/coalesce.rs`

- **鍵の失効と差分配信の再開を設計に含める** `+3`
  > 資格情報の期限に従い出力を止め、最新の Manifest／snapshot と前回送出済みの差分基準を使い分ける。部分配送ではセル／LOD の回復経路を持つ。安全境界の失敗を空間内容の正しさと混同しない。
  > 対象ファイル: `client/host-server/src/host_loop.rs:45-70,86-107`、`client/host-server/src/network_worker/coordinator.rs:89-129`、`client/host-server/src/network_worker/publish`

### client/app・HostSupervisor — 端末体験と故障隔離

- **Join は子ホストを伴わず、運営時のみプロセスを管理する** `+3`
  > Launcher から移った監督機能は、ready／loopback IPC と Windows Job Object／Linux の親死シグナルを揃える。親から子へ短命 access JWT は渡すが refresh token の正本は渡さない。完全なホスト移譲は別課題。
  > 対象ファイル: `client/app/src/host_supervisor.rs:1-38,242-446,718-758`、`protocol/src/host_ipc.rs`

- **描画の正本・見た目の予測・アセット失敗を分離** `+3`
  > 閲覧用の CAS データは上限内で受け、BLAKE3 一致後にデコード。失敗はプレースホルダへ隔離する。GPU での前後スナップショット補間とローカル所有物の予測は、ネットワークの正本に上書きしない。
  > 対象ファイル: `client/app/src/assets_fetch.rs:30-88,151-172`、`client/app/src/scene.rs:1013-1049,2602-2691`、`client/app/src/owned_prediction.rs:37-65,165-199`

- **Desktop／XR 差を入力と実行面に閉じ、資格情報を OS 注入から分ける** `+3`
  > 共通の UI 入力計画が秘密欄を直接書込みに限定し、Windows の一般文字注入だけ前景を確認する。OpenXR の有無による切替は表面層で扱い、ユーザー操作にリレーの責務を混ぜない。
  > 対象ファイル: `client/app/src/system_ui/keyboard_sink.rs:28-65,73-104`、`client/app/src/surface/desktop/ime_bridge_win.rs:57-63,352-413`、`client/app/src/surface`

- **音声のミュートを入口と再生引渡しで守る** `+3`
  > Fast Discard → 予算 → AEAD → Presence 鍵の署名 → 再生・証拠リングを順序付け、ミュート切替済みフレームの再流入をテストする。Presence の正しさは信頼済みホスト前提で、通報時の world の発行記録による帰属とは別。
  > 対象ファイル: `client/voice-bus/src/audio_rx.rs:663-800,1177-1185,1270-1384`、`client/voice-bus/src/voice_control.rs:458-496`

- **出力喪失を可視化し、音声だけを自律復旧する** `+2`
  > #497 の出力再オープンは後退上限と安定判定を持ち、WARN／状態変化のログを区別。入力喪失は送信承認を迂回して再開しない。仮想バックエンドに単体試験があり、実機マイク／出力の復旧を実測したわけではない。
  > 対象ファイル: `client/voice-bus/src/audio.rs:350-480,495-594`

**小計: +23 / -0 = 23点**（host +9、client +14）

## 転送・公開エッジ

### relay-server・relay-agent・edge

- **LAN と WAN を別構成にし、Zenoh に JWT を持たせない** `+3`
  > WAN は mTLS と CN ごとの default deny。sim の方向別 ACL と音声の対称 ACL を分ける。参加者単位の真正性やルーム鍵の責務をリレーに持たせない。
  > 対象ファイル: `relay-server/config.json5:1-24`、`relay-server/config.wan.json5:23-61,111-151,233-274`

- **互換 Agent が Allocation と証明書を別プロセスで担当** `+3`
  > JWKS と `aud`／`relay_id` を検証し、署名の前に JTI を予約して、署名失敗では再試行を可能にする。証明書の CN は申告値を権限として使わない。これは門番設計の加点で、OpenSSL の互換性失敗は別件。
  > 対象ファイル: `relay-agent/src/lib.rs:480-536,559-614,746-814`

- **公開 HTTP の ingress と拠点内 S2S を切り分ける** `+2`
  > Cloudflare Tunnel のテンプレートでは auth の `/dev/*` と `/internal/*` に 404、用途別 hostname を loopback へ向け、残余も 404 とする。対応する prod Compose の loopback バインドは検査で確認した。Tunnel 自体の構成反映・DNS・WAF・到達は未検証。
  > 対象ファイル: `edge/cloudflared/config.yml.example:9-30`、`.scripts/smoke-prod-compose.sh`

**小計: +8 / -0 = 8点**

## 横断評価

### テスト・可観測性・開発者体験

- **WAN の検証がタグだけでなく配送結果を観察する** `+4`
  > host→guest の LOD、guest 発の非配送、edit の配送と検証、音声の実バス・通報と監査を段階に分ける。静的タグ検査と実際の probe は違う保証。今回のローカルでは静的検査のみ通過。
  > 対象ファイル: `client/trust/src/bin/trust-probe.rs:1094-1437`、`client/voice-e2e-probe/src/main.rs:651-951`、`.scripts/smoke-compose-wan-e2e.sh:167-270`、`.github/workflows/e2e-compose.yml:79-152`

- **セットアップ・品質ゲート・配布の入口が揃う** `+2`
  > Rust と Elixir、共有パッケージ、prod 構成を共通 CI 入口から起動でき、Rust 依存監査と Windows 配布が別ジョブにある。auth／world の分離ボリュームは開発常駐コンテナとの交差を減らす。全コマンドが緑だったという加点ではない。
  > 対象ファイル: `.scripts/ci.sh:28-67,73-90,121-144,270-296`、`.github/workflows/rust-ci.yml`、`.github/workflows/windows-release.yml:25-75`

- **運用観測と公開トラフィックを分離する** `+2`
  > ループバックのメトリクスを持ち、配送滞留・入力拒否・配信・再取得など、境界ごとに観測の手掛かりを置く。高カーディナリティの ID を一律ラベルにしない設計で、公開 `/health` と診断ポートを分ける。
  > 対象ファイル: `auth-server/lib/auth/world_notify/dispatcher.ex:123-134`、`assets-server/lib/assets/metrics/server.ex`、`world-server/lib/world/metrics/server.ex`、`client/host-server/src/host_loop.rs:1004-1021`

- **信頼境界の非保証と前回の是正が対応する** `+2`
  > 仮想的な Spot-Check を保証から取り下げ、world の波及操作と端末での署名利用を分けた。さらに kick・outbox は設計表と実コード双方が変わっている。分散連合という目標そのものは完成扱いしない。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md:12-40,83-92,136-143`、`world-server/lib/world/verifier/ripple_engine.ex:1-13`、`world-server/lib/world/rooms/room_key.ex:309-349`、`auth-server/lib/auth/world_notify/dispatcher.ex:52-86`

**小計: +10 / -0 = 10点**

**強み合計: +96点（34項目）**
