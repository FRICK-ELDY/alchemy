# Alchemy 第2評価者 — 具体的な強み（2026-12-22）

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている |
| +2 | 業界の一般的なベストプラクティスに沿う |
| +3 | 同規模・同種の平均を明確に上回る |
| +4 | プロダクションレベルのゲームエンジン・OSS と比較して遜色ない |
| +5 | このクラスの個人プロジェクトでは見たことがない卓越した実装 |

前回（2026-12-12）の検証済み基盤を再確認したうえで、`460f83b..5054ae31` で本番経路に入った実装だけを追加した。ファイル分割後のパスは現行に合わせた。

## 運営側コア

### auth-server — ID の正本と HTTP 境界

- **アカウントと実行サービスを分離** `+3`
  > ID と資格情報は auth に置き、Argon2id と未登録アカウント向けの検証経路を持つ。world 側は共有 JWKS で Bearer を検証する。空間・CAS とパスワードを結び付けない。
  > 対象ファイル: `auth-server/lib/auth/password.ex:1-35`、`auth-server/lib/auth/accounts.ex`、`world-server/lib/world_web/plugs/authenticate_user.ex`
- **RS256／JWKS とセッション寿命の独立管理** `+3`
  > `kid` 付き署名鍵と JWKS、リフレッシュのローテーション、ログアウトの失効を分ける。JWT クレームの埋め込みは、オフライン検証サービス側で即時失効を保証するという意味ではない。
  > 対象ファイル: `auth-server/lib/auth/token/keys.ex`、`auth-server/lib/auth/token.ex`
- **ToS 再同意と社会グラフの配送を障害境界で分ける** `+3`
  > 再同意ではロックとトークン交換を同一トランザクションで扱う。社会グラフ変更時は outbox を同一トランザクションで保存し、配送遅延が変更を巻き戻さない。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex`、`auth-server/lib/auth/world_notify/outbox.ex`
- **公開・認証済み・S2S を HTTP の入口で分ける** `+2`
  > 認証、レート制限、内部トークンは独立 Plug。生存／準備・JWKS は別経路に置く。
  > 対象ファイル: `auth-server/lib/auth_web/router.ex:4-40`

**小計: +11 / -0 = 11点**

### assets-server — CAS・Quota・Spatial VCS

- **不変オブジェクトと所有者別 Quota の競合を分離** `+4`
  > BLAKE3 の CAS、所有者ごとの ref・grant、予約と確定を分離。同一所有者／ハッシュは再加算せず、失敗時に予約を補償しても、並行 PUT が使う共有 CAS 本体を削除しない。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:1-20`
- **認可を先に行い、CAS バックエンドを後で選ぶ** `+3`
  > BlobGrant・PlaceRead・RepoRead を独立した読取根拠とし、ローカル応答と S3 署名 URL 302 を同じ境界の後ろに置く。表示 MIME は返さず `application/octet-stream` + nosniff。
  > 対象ファイル: `assets-server/lib/assets_web/controllers/blob_controller.ex:29-70`
- **内容アドレスの VCS と出所証明** `+3`
  > 不変オブジェクトと可変 ref を分け、書込条件と Origin Cert の署名対象を明示する。Push / Cert は責務別サブモジュールへ分割済み。
  > 対象ファイル: `assets-server/lib/assets/vcs/`、`.workspace/0_doc/architecture/assets-server.md`
- **ローカル読取の欠損と障害が観測上も分離された** `+2`
  > 認可済みの欠損は 404、I/O 障害は詳細非開示の 503 と `Retry-After`。
  > 対象ファイル: `assets-server/lib/assets_web/controllers/blob_controller.ex:54-70`

**小計: +12 / -0 = 12点**

### world-server — 案内・入室門番・永続承認

- **Room Token と Allocation Token の発行責務を分離** `+4`
  > world の RS256 と `sub`・room・role／aud の契約を保持し、auth JWKS の確認から world の発行へ橋渡しする。匿名発行は本番既定 OFF。年齢不明は minor へ倒す。
  > 対象ファイル: `world-server/lib/world/token.ex`、`world-server/config/config.exs:73`、`world-server/lib/world/age_tier.ex:6`、`world-server/lib/world_web/router.ex:20-37`
- **kick／lease／署名世代の整合** `+4`
  > deny と鍵世代および active-host の解除を同じ条件付き更新に置く。Lease / RoomKey は責務別サブモジュールへ分割済み。
  > 対象ファイル: `world-server/lib/world/rooms/lease.ex`、`world-server/lib/world/rooms/room_key.ex`、`world-server/lib/world/verifier.ex:1-23`
- **Save が永続状態を変更する前に検証を集中し、破壊拒否を権限へ移した** `+3`
  > writer、revision、場面構造、複製元を確認してから canonical／overlay を確定する。P1-2 で件数しきい値を廃し、`verify_ripple(:save)` 経由で owner のみ canonical despawn を許す。1 件残し回避と所有者全削除の誤拒否は、この権限判定では起きない。
  > 対象ファイル: `world-server/lib/world/rooms/scene/save.ex:188-213`、`world-server/lib/world/verifier/default_ripple_engine.ex:19-40`、`.workspace/0_doc/architecture/world-server.md:17`
- **通報の受付・証拠帰属と配信経路の分離** `+4`
  > 音声なしの通報と証拠付きの通報を区別し、発行台帳の重複期間・署名を検証する。VoiceReports は facade / intake / purge に分割済み。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex`、`world-server/lib/world/moderation/voice_reports/intake.ex`
- **証拠 PUT の前に削除義務を永続する** `+2`
  > `put_pending` 墓標を PUT 前に書き、書けなければ PUT 自体を拒否する。受理 UPDATE が落ちても sweep が回収できる。開いている行が所有するキーは削除しない。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports/intake.ex:198-218`、`world-server/lib/world/moderation/voice_reports/purge.ex:130-147`
- **Web Guest 向け WT ticket を部屋権威側で発行する** `+2`
  > guest `/tokens` が WT ticket と `wt_endpoint` を出し、Gateway URI を `aud` に束縛する。部屋権威と拠点 CA を同じプロセスに戻さない。
  > 対象ファイル: `world-server/lib/world_web/router.ex`、`.workspace/0_doc/architecture/trust-boundary.md:53-75`

**小計: +19 / -0 = 19点**

## 共通契約・シミュレーション

### protocol — ワイヤ正本と検査

- **Manifest／Presence／Frame／Intent が別々の責務を持つ** `+3`
  > スーパープロジェクト直下の契約正本。空間値は binary64、GLB 本体は運ばず CAS 参照。キー式・room ID・liveliness の文法も集中させている。
  > 対象ファイル: `protocol/proto/`、`protocol/src/lib.rs:1-42`
- **暗号／デコードの検査順が明示的** `+3`
  > 個々のワイヤクラスで上限を持ち、署名と型別の検査を別にする。クレート根は `#![forbid(unsafe_code)]`。
  > 対象ファイル: `protocol/src/lib.rs:72`、`protocol/src/decode_limits/`、`protocol/src/wire_crypto/`
- **OTP と Rust で音声署名の正規バイトを固定** `+3`
  > 音声の Frame・Checkpoint の署名契約とクリップ intake を分離し、Rust が生成したベクタを OTP が照合する。
  > 対象ファイル: `protocol/src/audio_wire/`、`world-server/test/world/audio_wire_vector_test.exs`
- **公開用のスナップショットと差分を区別** `+1`
  > 差分の tick 判断を共通化し、SceneSnapshot は通常の Frame 更新だけに依存しない合流口になる。
  > 対象ファイル: `protocol/src/frame_tick.rs`、`protocol/proto/render_frame.proto`
- **署名互換の異版を入口 PIN と golden で固定した** `+3`
  > `PROTOCOL_PIN` は `0.30.0-s899`、前ピン `0.29.0-s24` は Manifest/Presence 述語で拒否する。`visual_overrides` を落とした再エンコードは検証失敗のまま。protocol CI が `render_frame_pin_compat` を明示実行する。ローカル `cargo test --locked` は 226 件成功。
  > 対象ファイル: `protocol/src/frame_tick.rs:20-36`、`protocol/tests/render_frame_pin_compat.rs:45-101`、`.github/workflows/protocol-ci.yml:97`
- **60Hz 経路の FrameDelta は再シリアライズせず外側署名する** `+3`
  > 封筒は `[host_sig(64B) || "ALCHFD01" || fb_payload]`。受信は長さ → ドメイン → Ed25519 → `"ALFD"` → Verifier → decode_limits → finite の順。`root_unchecked` は使わない。snapshot は Protobuf `RenderFrame` のまま分離する。配信周期が 30Hz である点は弱み側。
  > 対象ファイル: `protocol/src/frame_delta/mod.rs:5-16`、`protocol/src/frame_delta/envelope.rs:7-25`、`protocol/src/frame_delta/decode.rs:28-50`、`client/app/src/bus/frame/sample_gate.rs:97`

**小計: +16 / -0 = 16点**

### shared-sim — データ配置、局所編集、実行器

- **疎な外部 ID と密な実行データを分ける** `+4`
  > SoA・SparseSet と LBVH。`WireToLocal` は低密度域、user-root 帯、疎な高 ID を別に格納する。永続 ID の全面移行までは数えない。
  > 対象ファイル: `client/shared-sim/src/ids/mod.rs`、`client/shared-sim/src/lib.rs:1-16`
- **COW と種類別インデックス** `+3`
  > スナップショットは未変更の shard／値を共有する。kind index を更新時に保守する。
  > 対象ファイル: `client/shared-sim/src/scene_store/`
- **Dual-AST が持続編集と連続出力を別型にする** `+3`
  > Ring 1 / Ring 2 分離と tick 予算。host `step_dual_ast` が 60Hz で結線する。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/mod.rs:1-21`、`client/host-server/src/host_loop/tick/dual_ast.rs:7-33`
- **ComponentId は提案側から割り当て可能** `+2`
  > ピアの名前空間とローカル連番を組み合わせる。EntityId のクライアント採番は host 割当のまま（P2-2 スコープ外）。
  > 対象ファイル: `client/shared-sim/src/ids/mod.rs:134`
- **編集差分を物理バリアへ接続し、Sheet との競合順を固定した** `+2`
  > `drain_sim_patches` → remap → Carry-Over → Sheet sync → SimPatch 勝ち。未マップ ID は fail-closed スキップ。
  > 対象ファイル: `client/host-server/src/sim/epoch/mod.rs:5-20`、`client/host-server/src/live_edit/mod.rs:34-46`
- **Formula を型付き 2 レーン SoA カーネルとして本番 tick へ載せた** `+3`
  > `FormulaRoot` / `FormulaNode` から決定論 DAG を組み、Dataflow と Impulse を分ける。非有限値・循環・型不一致は fail-closed。定常 tick はヒープ確保しない、とカーネル文書が保証する。DSL パーサと Diff Apply、空間ノード描画が同じ AST を共有する。汎用コンテンツ VM やライブ計算証明までは数えない。
  > 対象ファイル: `client/shared-sim/src/dual_ast/mod.rs:1-29`、`client/shared-sim/src/dual_ast/kernel/mod.rs:1-21`、`client/host-server/src/host_loop/tick/dual_ast.rs:27-33`、`client/app/src/spatial_lens/formula_text/state.rs:1-12`
- **剛体 Step 2 を AVBD 既定にし、Collider / Grabbable / RigidBody を分けた** `+3`
  > host の `ActiveRigidSolver` は `AvbdRigidSolver`。質量の正本は RigidBody のみ。任意 `rapier` feature は比較用で、Rapier 型は境界の内側。辺-辺の厳密解や極端な質量比は保証表が非保証としている。
  > 対象ファイル: `client/host-server/src/sim/mod.rs:208`、`client/shared-sim/src/rigid_solver/avbd/solver.rs:75-80`、`.workspace/0_doc/architecture/client.md:41`
- **コンポーネント役割とプロシージャル Mesh をレジストリ正本にした** `+2`
  > `ComponentRole` で Mesh / Collider / PhysicsBody を解決し、異ロールは fail-closed。`ConeMesh` / `ConeCollider` は s-926 で帯域登録され、Dev Tool プレハブが同じ部品を使う。
  > 対象ファイル: `client/shared-sim/src/scene_store/components/assets/procedural_meshes/cone_mesh.rs:1-7`、`client/app/src/dev_tool/mod.rs:5-7`

**小計: +22 / -0 = 22点**

## ホストユーザー端末

### host-server — ゲート・シミュレーション・引継ぎ

- **入室証明を連続 Intent に毎回載せない** `+3`
  > Room Token でセッション公開鍵を束縛し、連続入力は署名済みセッションと有限値を確認する。
  > 対象ファイル: `client/host-server/src/main.rs:1-8`、`client/host-server/src/host_loop/mod.rs`
- **物理と配信を別の進行単位に置く** `+3`
  > 物理 60Hz と配信 30Hz を定数で固定し、符号化・送信は別 worker。保証表が配信を 60Hz と書く点は弱み側。
  > 対象ファイル: `client/host-server/src/host_loop/mod.rs:42-46`、`client/host-server/src/network_worker/publish/room/control.rs:38`
- **ライブ編集は認証・保護と区画制約を重ねる** `+3`
  > 区画の主体を ancestry 上で評価し、直接編集とバッチの sub-op を確認する。`edit/` は ACL・ops・batch へ分割済み。
  > 対象ファイル: `client/host-server/src/edit/`、`.workspace/0_doc/architecture/trust-boundary.md:100-121`
- **計画交代の検疫を fail-closed にし、期待ハッシュ欠落を起動停止にした** `+3`
  > Planned で snapshot 欠落は起動停止。tip が進んでいるのに `ALCHEMY_EXPECTED_OP_CHAIN_HASH` が無ければ拒否。CrashPromote は `select_best_crash_scene_candidate` を通す。HostSupervisor による env 注入は未配線で、保証表が非保証としている。
  > 対象ファイル: `client/host-server/src/sim_state/handover.rs:273-358`、`client/host-server/src/boot_resume.rs:296-358`、`client/host-server/src/sim_state/crash.rs:74-126`
- **snapshot queryable を tip キャッシュと soft レート制限の後ろへ移した** `+2`
  > 同一 `scene_rev` は SceneSnapshot を再利用し、再構築は COW clone を `live_edit` の外で行う。レート制限は ledger ロックより前。`session_pub` の所持証明はしない。
  > 対象ファイル: `client/host-server/src/snapshot_query.rs:1-14,90-118`、`client/host-server/src/queryables.rs:153-244`
- **オーバーレイ脱スポーンの打切りを追跡可能な未収束状態にした** `+2`
  > 再取得上限に達したら `OverlayResyncTracker` に id と世代を残し、後続 install で突き合わせる。メトリクス用カウンタを持つ。
  > 対象ファイル: `client/host-server/src/inventory_despawn/mod.rs:16-26`、`client/host-server/src/metrics/overlay_resync.rs:7-50`

**小計: +16 / -0 = 16点**

### client/app・client-core・HostSupervisor — 端末の体験と境界

- **役割に応じた子プロセス管理** `+3`
  > ホスト時だけ別プロセスを起動し、IPC の認証を分け、親死亡後の回収と秘密を渡しすぎない broker を持つ。起動実装は `host_supervisor/` 配下。
  > 対象ファイル: `client/app/src/host_supervisor/mod.rs:1-37`
- **描画で補間、直近予測、GPU 表示を順序づける** `+4`
  > 再生時計とレンダリング用フレームを分け、DisplayFrame 用列を再利用する。PBS／Toon と動的 Uniform 槽。絶対 FPS は未測定。
  > 対象ファイル: `client/app/src/sync/epoch_view/display.rs`、`client/app/src/scene/gpu/`
- **Desktop／XR で共通の空間編集投影を使う** `+3`
  > Spatial Lens の Hierarchy 検索は Desktop キーボードと extract 状態へ結線された。Hierarchy の折りたたみ、参照グラブ、ドロップ Reparent も本番 UI にある。
  > 対象ファイル: `client/app/src/spatial_lens/controller/session.rs:148-175`、`client/app/src/surface/desktop/winit_handler/keyboard.rs:146-152`、`client/app/src/spatial_lens/extract/state/text_edit.rs:133-183`
- **純ロジック分離にクロスビルドを伴う** `+3`
  > Clock／Transport 契約と Material、照明、Pending Edit、Undo、Gizmo を `client-core` へ置く。wasm32 CI は `web-guest` の `.wasm` 生成まで見る。
  > 対象ファイル: `client/client-core/src/`、`.github/workflows/rust-ci.yml:202-226`
- **音声のローカル安全策が空間同期の障害に波及しにくい** `+4`
  > 早期ミュートと有限キュー、Leave と鍵世代での整理。端末は Space／Voice の中継器にならない。
  > 対象ファイル: `client/voice-bus/src/lib.rs`、`client/app/src/voice/`
- **Custom transport の既定が意味に沿う** `+2`
  > 未指定の遠隔ホストは HTTPS／TLS。remember-me の epoch はテスト時に注入でき、プロセス全域の競合を避ける。
  > 対象ファイル: `client/app/src/prefs/operator/vault_sync.rs:40-53`、`client/app/src/prefs/operator/tests.rs:37-56`
- **DashState を資格情報と入室進行で型分割した** `+2`
  > `ConnectionEdit` と `RoomSession` を `DashState` の入れ子にし、接続編集とセッション進行の変更単位を分けた。
  > 対象ファイル: `client/app/src/system_ui/dash/state/model.rs:48,145,262-289`
- **Formula の空間ノードを定数ドローで描く** `+2`
  > Unpacked 時だけノードカード・ベジェワイヤ・MSDF ラベルを最大 3 ドロー／眼で出す。Packed 時はパスを開始しない。実 HMD での負荷は未測定。
  > 対象ファイル: `client/app/src/dual_editor/mod.rs:1-2`、`.workspace/0_doc/architecture/current/10_client_app.md:59`
- **共有 SceneInspector と UIX を SceneStore 上の Slot にした** `+2`
  > ルーム接続中の Inspector は共有 Slot として見え、掴み移動できる。Context Radial も所有者限定 ACL で共有される。完全な Resonite 互換までは数えない。
  > 対象ファイル: `.workspace/0_doc/architecture/current/10_client_app.md:56-57`
- **Web Guest を native と同じワイヤ契約で狭く入室させる** `+2`
  > `web-guest` は Room Token / `room_key` を Gateway に渡さず、S0 login → `/tokens` → RAM `session_sk` → WT lease を進める。公開配布・完全 3D・音声・XR は非保証。
  > 対象ファイル: `client/web-guest/Cargo.toml:1-11`、`.workspace/0_doc/architecture/client.md:15`
- **Dev Tool Desktop MVP が Cone プレハブと既存 Inspector を結ぶ** `+1`
  > Live 中に黄色 Cone をスポーンし、先端ヒットで対象を選び、既存 Spatial Lens を開く。XR 結線は弱み側。
  > 対象ファイル: `client/app/src/dev_tool/mod.rs:1-16`、`client/app/src/surface/desktop/winit_handler/keyboard.rs:234`

**小計: +28 / -0 = 28点**

## 転送・公開エッジ

### relay-server・relay-agent・wt-gateway・edge

- **Zenoh が転送だけを担う** `+3`
  > WAN の TLS＋mTLS／既定拒否／CN ごとの key family。JWT・動的な部屋権限は転送プロセスに入れない。
  > 対象ファイル: `relay-server/config.wan.json5:1-27`
- **短命な Relay 証明書の発行を独立運用** `+4`
  > Allocation の issuer／audience・期限・JWKS と、CA が署名する役割 CN を別プロセスに閉じる。OpenSSL 3.4+ を起動時に確認する。ローカル `cargo test --locked` は 55 件成功。
  > 対象ファイル: `relay-agent/src/lib.rs:1-19`
- **Web 経路の allocate を ticket 必須の案 A′ にした** `+3`
  > `POST /v1/wt/allocate` は WT ticket + CSR + binding を要求し、無 ticket では署名しない。ネイティブ Allocation とは入口を分ける。
  > 対象ファイル: `relay-agent/src/lib.rs:12-15`、`relay-agent/src/wt_allocate/mod.rs:4`
- **Gateway は第2壁の鍵を持たず、1-RTT 認証後にだけ Zenoh を開く** `+3`
  > ticket 検証と T1 登録の前に allocate しない。認証前 datagram は捨てる。1 WT = 1 mTLS = 1 prefix。license は Apache-2.0。本番配布と CDN 配置は非保証。
  > 対象ファイル: `wt-gateway/src/lib.rs:1-32`、`wt-gateway/Cargo.toml:1-6`、`wt-gateway/LICENSE:1`
- **公開 HTTP を loopback へ寄せる** `+2`
  > Tunnel の出方向接続で auth／world／assets を公開し、auth の `/dev/*` と `/internal/*` を ingress で閉じる。
  > 対象ファイル: `edge/cloudflared/config.yml.example:15-30`

**小計: +15 / -0 = 15点**

## 横断評価

### テスト・DX・運用・保守

- **単体／境界統合／WAN の検証層を分ける** `+4`
  > protocol / host fuzz、Elixir HTTP／DB、Compose E2E、WT Compose を分離。`#929` 時点で Protocol / World / Assets / Rust / E2E / WT 系が成功。`#932` でも Rust CI と E2E が成功。
  > 対象ファイル: `.github/workflows/protocol-ci.yml`、`.github/workflows/e2e-compose.yml`、`.github/workflows/wt-prod-gateway-compose.yml`
- **運用で使える測定と測定限界を切り分ける** `+3`
  > host の tick 計測、CAS の障害分類、音声負荷の記録ジョブ。性能の必須回帰ゲートとは扱わない。
  > 対象ファイル: `client/host-server/src/metrics/`、`.github/workflows/voice-load-e2e.yml`
- **依存環境と可搬性を検証可能な入口へまとめる** `+3`
  > ローカル CI とサービス別ジョブを保持する。3 サービスの `mix hex.audit` は評価日に勧告ゼロ。日次監査ワークフローがある。
  > 対象ファイル: `.scripts/ci.sh`、`.github/workflows/daily-deps-audit.yml:1-31`、`auth-server/mix.lock`（`decimal 3.2.1` / `hpax 1.1.1`）
- **信頼境界と現行コード地図が保証しないことを明示し、S28 以降も追記している** `+3`
  > 編集 op 表、Save の `verify_ripple`、snapshot キャッシュ、WT Gateway、Formula、ConeMesh、Dev Tool が正本から辿れる。PR テンプレートに architecture 更新欄がある。残ドリフトは弱み側。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md:16-20,100-121`、`.workspace/0_doc/architecture/current/README.md:1-27`、`.github/pull_request_template.md:5-9`
- **本番ソースを 500 行以下の保証単位へ分割した** `+2`
  > 評価日の走査では、テストを除く `.rs` / `.ex` に 500 行超は見当たらない。`world-server/config/runtime.exs` は 524 行で、設定ファイルとして残る。テストファイルの肥大は対象外。
  > 対象ファイル: `client/`、`protocol/`、`world-server/lib/`、`client/host-server/src/`

**小計: +15 / -0 = 15点**

**強み合計: +154点（55項目）**
