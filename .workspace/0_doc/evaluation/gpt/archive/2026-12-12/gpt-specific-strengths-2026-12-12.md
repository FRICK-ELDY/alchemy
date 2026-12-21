# Alchemy 第2評価者 — 具体的な強み（2026-12-12）

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている |
| +2 | 業界の一般的なベストプラクティスに沿う |
| +3 | 同規模・同種の平均を明確に上回る |
| +4 | プロダクションレベルのゲームエンジン・OSS と比較して遜色ない |
| +5 | このクラスの個人プロジェクトでは見たことがない卓越した実装 |

## 運営側コア

### auth-server — ID の正本と HTTP 境界

- **アカウントと実行サービスを分離** `+3`
  > ID と資格情報は auth に置き、Argon2id と未登録アカウント向けの検証経路を持つ。world 側は共有 JWKS で Bearer を検証する。空間・CAS とパスワードを結び付けない。
  > 対象ファイル: `auth-server/lib/auth/password.ex:1-35`、`auth-server/lib/auth/accounts.ex:92-106`、`world-server/lib/world_web/plugs/authenticate_user.ex:8-27`
- **RS256／JWKS とセッション寿命の独立管理** `+3`
  > `kid` 付き署名鍵と JWKS、リフレッシュのローテーション、ログアウトの失効を分ける。JWT クレームの埋め込みは、オフライン検証サービス側で即時失効を保証するという意味ではない。
  > 対象ファイル: `auth-server/lib/auth/token/keys.ex:49,128-145`、`auth-server/lib/auth/token.ex:12-33,111-124`、`auth-server/lib/auth/accounts.ex:215-273`
- **ToS 再同意と社会グラフの配送を障害境界で分ける** `+3`
  > 再同意ではロックとトークン交換を同一トランザクションで扱う。社会グラフ変更時は outbox を同一トランザクションで保存し、配送遅延が変更を巻き戻さない。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex:134-192`、`auth-server/lib/auth/world_notify/outbox.ex:3-51`、`auth-server/lib/auth/world_notify/dispatcher.ex:52-95`
- **公開・認証済み・S2S を HTTP の入口で分ける** `+2`
  > 認証、レート制限、内部トークンは独立 Plug。生存／準備・JWKS は別経路に置き、友達検索は署名済みユーザー向けの有界クエリに限る。
  > 対象ファイル: `auth-server/lib/auth_web/router.ex:4-79`

**小計: +11 / -0 = 11点**

### assets-server — CAS・Quota・Spatial VCS

- **不変オブジェクトと所有者別 Quota の競合を分離** `+4`
  > BLAKE3 の CAS、所有者ごとの ref・grant、予約と確定を分離。同一所有者／ハッシュは再加算せず、失敗時に予約を補償しても、並行 PUT が使う共有 CAS 本体を削除しない。DB とオブジェクトストアの責務を跨ぐ設計として強い。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:3-10,140-210,242-319`
- **認可を先に行い、CAS バックエンドを後で選ぶ** `+3`
  > BlobGrant・PlaceRead・RepoRead を独立した読取根拠とし、ローカル応答と S3 署名 URL 302 を同じ境界の後ろに置く。DB メタの存在だけで読取は成立しない。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:490-525,542-582`、`assets-server/lib/assets_web/controllers/blob_controller.ex:29-72`
- **内容アドレスの VCS と出所証明** `+3`
  > 不変オブジェクトと可変 ref を分け、書込条件と Origin Cert の署名対象を明示する。Git 相当の管理思想を VR の持出しに適用しているが、fork／完全な clone は数えない。
  > 対象ファイル: `assets-server/lib/assets/vcs/cert.ex`、`assets-server/lib/assets/vcs/push.ex`、`.workspace/0_doc/architecture/assets-server.md:26,31,104-110`
- **ローカル読取の欠損と障害が観測上も分離された** `+2`
  > 認可済みの欠損は 404、I/O 障害は詳細非開示の 503 と専用カウンタ。障害時の判断が HTTP と運用の双方で揃った。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:529-575`、`assets-server/test/assets_web/controllers/blob_controller_test.exs:307-361`

**小計: +12 / -0 = 12点**

### world-server — 案内・入室門番・永続承認

- **Room Token と Allocation Token の発行責務を分離** `+4`
  > world の RS256 と `sub`・room・role／aud の契約を保持し、auth JWKS の確認から world の発行へ橋渡しする。認証は公開ヘルス／JWKS と分かれ、匿名発行は本番既定 OFF。年齢・ToS は空間計算ではなく入室の門番に置く。
  > 対象ファイル: `world-server/lib/world/token.ex:10-79`、`world-server/lib/world/allocation_token.ex:10-79`、`world-server/lib/world_web/router.ex:6-65`、`world-server/config/runtime.exs:50-59,281`
- **kick／lease／署名世代の整合** `+4`
  > deny と鍵世代および active-host の解除を同じ条件付き更新に置く。配信用の出所証明と、物理計算が正しいかは別。Pure Elixir の門番に残す責務が明確。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex:300-349`、`world-server/lib/world/rooms/lease.ex:162-245`、`world-server/lib/world/verifier.ex:1-25`
- **Save が永続状態を変更する前に検証を集中** `+3`
  > writer、revision、場面構造、複製元を確認してから canonical／overlay を確定する。S25 は複数オブジェクトの全消去を一部の形で拒否する保護を追加。編集 ACL の完全な再実行や悪意あるホスト全般を防ぐ仕組みとしては数えない。
  > 対象ファイル: `world-server/lib/world_web/controllers/room_controller.ex:830-884`、`world-server/lib/world/rooms/scene.ex:294-305,336-386`
- **通報の受付・証拠帰属と配信経路の分離** `+4`
  > 音声なしの通報と証拠付きの通報を区別し、発行台帳の重複期間・署名を検証する。証拠の受理、同じ request の再送、保持期限は、ライブ音声の経路や在室証明と分ける。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex:351-376,517-604`、`world-server/lib/world/moderation/voice_report_verifier.ex`、`.workspace/0_doc/architecture/current/06_world_server.md:137-189`
- **証拠ストア単独障害に永続的な再試行を追加** `+2`
  > 墓標・世代比較・公平な再走査を導入し、DB が稼働している限り、閉鎖競合で遅れて生まれたオブジェクトも追跡する。DB 同時障害で失う保証は弱み側に分離した。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex:255-350,549-570`、`world-server/test/world_web/controllers/voice_report_controller_test.exs:906-1021`

**小計: +17 / -0 = 17点**

## 共通契約・シミュレーション

### protocol — ワイヤ正本と検査

- **Manifest／Presence／Frame／Intent が別々の責務を持つ** `+3`
  > スーパープロジェクト直下の Protobuf が契約正本。RenderFrame は binary64 の空間値を持ち、GLB 本体は運ばず CAS 参照で解決する。キー式・room ID・liveliness の文法も集中させている。
  > 対象ファイル: `protocol/proto/{scene_manifest,render_frame,presence,input_events}.proto`、`protocol/src/lib.rs:629-655,897-937,1155-1190`
- **暗号／デコードの検査順が明示的** `+3`
  > 個々のワイヤクラスで上限を持ち、署名と型別の検査を別にする。新旧の署名契約の更新漏れは別途減点した。
  > 対象ファイル: `protocol/src/decode_limits.rs:189-254,524-610`、`protocol/src/wire_crypto.rs:83-118`
- **OTP と Rust で音声署名の正規バイトを固定** `+3`
  > 音声の Frame・Checkpoint の署名契約とクリップ intake を分離し、Rust が生成したベクタを OTP が照合する。ワイヤの同意を同一言語の往復テストだけに依存しない。
  > 対象ファイル: `protocol/src/audio_wire.rs`、`protocol/src/voice_report_intake.rs`、`world-server/test/world/audio_wire_vector_test.exs:8-60`
- **公開用のスナップショットと差分を区別** `+1`
  > 差分の tick 判断を共通化し、SceneSnapshot は通常の Frame 更新だけに依存しない合流口になる。
  > 対象ファイル: `protocol/src/lib.rs:1070-1107`、`protocol/proto/render_frame.proto:8-36`

**小計: +10 / -0 = 10点**

### shared-sim — データ配置、局所編集、実行器

- **疎な外部 ID と密な実行データを分ける** `+4`
  > SoA・SparseSet と LBVH を採用。S26 の `WireToLocal` は低密度域、user-root 帯、疎な高 ID を別に格納する。3層の型の意味は具体化したが、ホストの運用経路で全 ID がこの表に移行済みとは扱わない。
  > 対象ファイル: `client/shared-sim/src/lib.rs:1-32`、`client/shared-sim/src/ids.rs:179-224,228-383`、`client/host-server/src/sim/epoch.rs:698-794`
- **S17 の COW と種類別インデックス** `+3`
  > スナップショットは未変更の shard／値を共有する。kind index を更新時に保守し、描画側が全コンポーネントの再走査を避ける足場を用意した。無条件の O(1) 更新や実機速度を保証するものではない。
  > 対象ファイル: `client/shared-sim/src/scene_store/cow_tables.rs:130-185,430-474`、`client/shared-sim/src/scene_store/store.rs:298-311`、`client/shared-sim/src/scene_store/snapshot.rs:232-273`
- **S20／S28 の Dual-AST が持続編集と連続出力を別型にする** `+3`
  > タイマーによる姿勢／一部の光・発光出力は Ring 2 へ分け、Ring 1 の離散変更には予算を置く。S28 の算術／汎用書込は既存レジストリと型解決に沿う。汎用コンテンツ VM、無制限のグラフ、本番の複数作品での実績までは数えない。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel.rs:241-370,377-410`、`client/shared-sim/src/dual_ast/ast.rs`、`client/shared-sim/src/dual_ast/mod.rs:660-689`、`client/shared-sim/src/scene_store/registry.rs`
- **S19 の ComponentId は提案側から割り当て可能** `+2`
  > ピアの名前空間とローカル連番を組み合わせ、端末は既知の使用済み ID を避ける。衝突しない条件は名前空間が異なる場合に限る。S28 の EntityId とは利用経路・確度が異なる。
  > 対象ファイル: `client/shared-sim/src/ids.rs:89-102`、`client/app/src/spatial_lens/extract/mod.rs:473-485,1234-1266`
- **S26 が編集差分を物理バリアへ実際に接続** `+2`
  > Scene Store の差分を tick 側で排出し、ID remap と Carry-Over 後の書込順を決めた。多重投影が残ることとは別に、差分の合流点が明確になった。
  > 対象ファイル: `client/host-server/src/host_loop.rs:1170-1183`、`client/host-server/src/sim/epoch.rs:1334-1350`

**小計: +14 / -0 = 14点**

## ホストユーザー端末

### host-server — ゲート・シミュレーション・引継ぎ

- **入室証明を連続 Intent に毎回載せない** `+3`
  > Room Token でセッション公開鍵を束縛し、連続入力は署名済みセッションと有限値を確認する。Presence、liveliness、TTL、更新失敗時の hard-expiry で再入室・解放が判定できる。
  > 対象ファイル: `client/host-server/src/main.rs:138-146,300-346`、`client/host-server/src/host_loop.rs:30-100`、`client/host-server/src/presence.rs`
- **物理と配信を別の進行単位に置く** `+3`
  > 現行は固定 60Hz／30Hz。符号化・送信は別 worker へ渡し、純デルタが欠けたときの回復・再開と物理周期を分ける。可変配信レートや Rapier 同等性は加点外。
  > 対象ファイル: `client/host-server/src/host_loop.rs:30-34,1362-1414`、`client/host-server/src/network_worker/publish/room.rs:330-525`
- **S22 のライブ編集は認証・保護と区画制約を重ねる** `+3`
  > 区画の主体を ancestry 上で評価し、直接編集とバッチの sub-op を確認する。ローカル編集の拒否と、world の永続 Save 承認とは別の防御層である。
  > 対象ファイル: `client/host-server/src/edit.rs:384-417,481-580,5206-5213`
- **S24／S25 が引継ぎの状態と入口を具体化** `+3`
  > 計画引継ぎでは物理・Scene Store・複製出所・Dual-AST の状態を一本化。既存の canonical だけでなく snapshot 内の live entity を物理に戻す。CrashPromote では取得できた署名付き snapshot の復元を追加したが、実クラッシュ後に生存クライアントから候補収集する保証や、本経路で既知の op-chain と必ず照合する保証はない。
  > 対象ファイル: `client/host-server/src/sim_state.rs:329-401,531-660`、`client/host-server/src/sim/resume.rs:73-149`、`client/host-server/src/main.rs:1370-1412,1439-1494`

**小計: +12 / -0 = 12点**

### client/app・client-core・HostSupervisor — 端末の体験と境界

- **役割に応じた子プロセス管理** `+3`
  > ホスト時だけ別プロセスを起動し、IPC の認証を分け、親死亡後の回収と秘密を渡しすぎない broker を持つ。廃止された launcher と二重計上しない。
  > 対象ファイル: `client/app/src/host_supervisor.rs:1-40,102-145,511-524,1082-1093`、`.workspace/0_doc/architecture/launcher.md:3-22`
- **描画で補間、直近予測、GPU 表示を順序づける** `+4`
  > 再生時計とレンダリング用フレームを分け、S17 で DisplayFrame 用列の再利用を追加。S18／S23 は material の世代スキップ・PBS／Toon のバケット分離・動的 Uniform 槽を導入し、描画パスから `shared.world` のロックを除いた。すべてのロックを除いたわけではなく、絶対 FPS も未測定。
  > 対象ファイル: `client/app/src/epoch_view.rs:298-414`、`client/app/src/scene/gpu.rs:801-920,1438-1612`、`client/app/src/material.rs`
- **Desktop／XR で共通の空間編集投影を使う** `+3`
  > S22／S24 の CJK テキスト・描画経路は Desktop／XR の双方が Tier2 へ結線。S24 は Undo のキーを対象コンポーネントまで絞り、Material／Light の一時値も持続値と分ける。XR 実機操作・IME の機種差までは未検証。
  > 対象ファイル: `client/app/src/spatial_lens/controller.rs:381-468`、`client/app/src/surface/desktop/mod.rs:3150-3164`、`client/app/src/surface/xr/core.rs:1858-1874`、`client/client-core/src/undo_stack.rs`
- **S21／S27 の純ロジック分離にクロスビルドを伴う** `+3`
  > Clock／Transport 契約と Material、照明、Pending Edit、Undo を `client-core` へ移し、`scene` では GPU 面とテストを分離。WASM はクレートのコンパイルをゲートにしており、Web 版が動くことまで意味しない。
  > 対象ファイル: `client/client-core/src/lib.rs:1-34`、`client/app/src/scene/{mod,gpu,tests}.rs`、`.github/workflows/rust-ci.yml:172-192`
- **音声のローカル安全策が空間同期の障害に波及しにくい** `+4`
  > 早期ミュートと有限キュー、音声失敗時の再開、Leave と鍵世代での整理を持つ。明示選択だけが RAM から通報添付へ進み、端末は Space／Voice の中継器にはならない。
  > 対象ファイル: `client/voice-bus/src/lib.rs`、`client/app/src/voice_report.rs`、`client/app/src/system_ui/dash/report.rs`、`.workspace/0_doc/architecture/client.md:35-37`
- **Custom transport の既定が意味に沿う** `+2`
  > 未指定の遠隔ホストは HTTPS／TLS、明示的な遠隔平文は同じ接続先での再操作を求める。ユーザー選択の LAN 例外と、公開側の安全な既定を分けた。
  > 対象ファイル: `client/app/src/operator_prefs.rs:280-371`、`client/app/src/system_ui/dash/state.rs:1429-1482`

**小計: +19 / -0 = 19点**

## 転送・公開エッジ

### relay-server・relay-agent・edge

- **Zenoh が転送だけを担う** `+3`
  > ローカル／LAN と WAN を分け、WAN の TLS＋mTLS／既定拒否／CN ごとの key family を設定する。JWT・動的な部屋権限の検証は転送プロセスに入れない。
  > 対象ファイル: `relay-server/config.json5:2-20`、`relay-server/config.wan.json5:21-67,150-205`
- **短命な Relay 証明書の発行を独立運用** `+4`
  > Allocation の issuer／audience・期限・JWKS と、CA が署名する役割 CN を別プロセスに閉じる。OpenSSL の最低版は起動時に確認し、署名条件を緩めない。
  > 対象ファイル: `relay-agent/src/lib.rs:43-57,274-316,408-454,559-625`、`relay-agent/src/openssl_version.rs:24-108`
- **公開 HTTP を loopback へ寄せる** `+2`
  > Tunnel の出方向接続で auth／world／assets を公開し、auth の dev／internal を ingress で閉じる。実拠点での設定・IP 秘匿の運用確認は未実施。
  > 対象ファイル: `edge/cloudflared/config.yml.example:15-30`、`edge/cloudflared/README.md:3-26`

**小計: +9 / -0 = 9点**

## 横断評価

### テスト・DX・運用・保守

- **単体／境界統合／WAN の検証層を分ける** `+4`
  > ロック済みユニット、Elixir の HTTP／DB、共通 fixture、Compose E2E、protocol／host fuzz を分離。WAN 音声は配送・否定系・鍵更新・切断・ToS を確認する。ただし同一版の E2E で、異版署名や実 HMD は別問題。
  > 対象ファイル: `.github/workflows/protocol-ci.yml:30-77`、`.github/workflows/host-fuzz-ci.yml:21-40`、`.github/workflows/e2e-compose.yml`、`.scripts/smoke-voice-wan-e2e.sh:17-46`
- **運用で使える測定と測定限界を切り分ける** `+3`
  > host の Sheet／Arena 計測、CAS の障害分類、音声負荷の JSON 採取がある。負荷ジョブを実機の遅延 SLA や性能の必須回帰ゲートとは扱わない。
  > 対象ファイル: `client/host-server/src/host_loop.rs:442-451`、`assets-server/lib/assets/metrics.ex:151-153`、`.github/workflows/voice-load-e2e.yml:1-15,46-60`
- **依存環境と可搬性を検証可能な入口へまとめる** `+3`
  > ローカル CI とサービス別ジョブを保持し、world の共通 testdata を読み取り専用で供給する。Windows の ZIP 事前配布は実装済みだが、署名済みインストーラーや実機確認までは数えない。
  > 対象ファイル: `.scripts/ci.sh:119-147`、`world-server/docker-compose.yml:32-38`、`.github/workflows/windows-release.yml:1-21,67-105`、`README.md:34-79`
- **信頼境界と現行コード地図が「保証しないこと」を明示** `+3`
  > 前回欠落した音声の実行経路を各サービスとワイヤの地図に反映し、保証表で実装済み／運用上の非保証を分けた。Vision の分散連合は目標、Verifier のライブ計算検査は追わないという区別が明確。
  > 対象ファイル: `.workspace/vision.md:1-10`、`.workspace/0_doc/architecture/overview.md:111-117`、`.workspace/0_doc/architecture/current/{02_runtime_flows,06_world_server,07_protocol,09_client_workspace}.md`、`.workspace/0_doc/architecture/trust-boundary.md`

**小計: +13 / -0 = 13点**

**強み合計: +117点（39項目）**
