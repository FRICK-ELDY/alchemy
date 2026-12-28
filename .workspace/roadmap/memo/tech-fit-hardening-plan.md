# Alchemy メモ — 技術選定の見直しと基盤改善のスライス分割

* **種別**: `memo/` 実装分割（正本は各スライス）
* **日付**: 2026-12-28
* **調査時点**: `c86a5f8e`（コードの静的調査。実行時の計測は各スライスで行う）

---

## 目的

[目標アーキテクチャ](../../0_doc/architecture/overview.md#技術選定の原則)に従い、Elixir/OTP による運営管理と Rust による空間実行を維持する。通信は **配送（何を誰に）・転送（どう運ぶか）・連合（運営間で何を許すか）** に分け、性能と相互運用を別々に検証する。

## 通信と連合の進め方

1. **契約を先に決める。** [配送契約](../../../protocol/peer-delivery.md)に鮮度・順序・欠落時の復旧・操作の確定主体を置く。空間購読は Zenoh、WAN 転送の第一候補は QUIC。Web は [WebTransport Gateway](../../0_doc/architecture/wt-gateway.md) の対応範囲で同じ意味を守る。転送ライブラリ固有の設定を公開仕様の必須条件にしない。
2. **基準を作る。** [s-1248](../slices/relay/s-1248-wan-transport-baseline.md) で現行 TLS/TCP を測る。Host の送信処理整理（s-1238）と並行できる。途中で基準版が変われば比較相手も再測定する。
3. **変更を一つずつ比べる。** s-1209 で TCP のまま QoS の差を測り、s-1210 で同じ QoS のまま QUIC Stream と混合配送を比較する。同一 PC の短絡経路（s-1213）は WAN 系列から外す。
4. **連合は独立に進める。** [s-1246](../slices/federation/s-1246-exhibit-https-interop.md) で相手の技術スタックに依存しない展示交換を実証する。QUIC の採否は着手条件にしない。本人確認や素材の利用許諾は[別の合意](federation-plan.md)とする。
5. **実機で判断する。** [s-1247](../slices/relay/s-1247-wan-transport-decision.md) で操作・音声・運営費を確認する。改善が再現しなければ現状維持。配送側の制約が残る場合のみ専用 Gateway、音声だけが悪化する場合は音声分離を次の比較候補にする。独自転送プロトコルの開発や既定切替は含めない。

## 設計判断

- **物体物理は AVBD に統一する。** インベントリからの取り出し、デモシーンのコイン、Inspector の Sphere 作成、Prefab 生成をコンポーネント方式へ移行し、host 側の XPBD と旧形式ノードを廃止する。保存済みの旧形式物体は移行しない。
- **取り出した物体が落下するかは保存時に決める。** `RigidBody` の `enabled` をインベントリに保存し、取り出し時に復元する。
- **アバターの揺れ物はクライアント側 XPBD に残す。** `AvatarRigBuffer` 上の `avatar_rig/xpbd_step.rs` は引退対象に含めない。
- **プレイヤー移動は専用のキャラクターコントローラーの責務とする。** 物体との当たり判定は衝突レイヤーで明示する。
- **検証と認可は弱めない。** 署名、AEAD、ACL、所有権の検証は各スライスで維持する。
- **新規依存と、破壊的な依存更新・権限や暗号に触れる依存更新は着手前に人承認を得る。** 依存ツリーに既にあるクレートを直接依存にする場合も同様とする。
- **ライセンス境界を守る。** 共通化する場合は Apache-2.0 側に置き、Apache-2.0 のクレートから MPL-2.0 のコードへ依存させない。
- **ワイヤの破壊的変更は `PROTOCOL_PIN` を更新する。** 近い時期に行う変更はまとめて更新してよい。

## 着手順の目安

1. 不具合の修正（Origin Cert 鍵、vcs-store の入力検証、XR の描画同期）
2. セル配信、wt-gateway、アセットのアップロード、ルーム接続の非同期化
3. コンポーネント方式への移行と物体物理の統一
4. 永続化、OTP、描画、ビルドまわりの改善
5. 計測や設計判断を伴う中長期の項目

## スライス一覧

### 物体物理とコンポーネント方式

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1200](../slices/world-editing/s-1200-component-spawn-migration.md) | 生成経路をコンポーネント方式へ移行する | s-788, s-814 |
| [s-1201](../slices/world-editing/s-1201-grab-follow-and-collision-layers.md) | 掴み追従・接触判定の分離と衝突レイヤー | s-790, s-1112 |
| [s-1202](../slices/world-editing/s-1202-retire-host-xpbd-and-legacy-nodes.md) | host 側 XPBD と旧形式ノードを廃止する | s-1200, s-1201 |

### 不具合の修正

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1203](../slices/assets/s-1203-origin-cert-runtime-key.md) | Origin Cert の署名鍵を本番で設定できるようにする | x0065, x00ca |
| [s-1204](../slices/assets/s-1204-vcs-store-blob-input-validation.md) | vcs-store のハッシュ検証と送信対象の検証を強化する | x00cd, s-1105 |

### リアルタイム通信

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1205](../slices/wire-protocol/s-1205-cell-frame-overrides-and-acks.md) | セル配信でも見た目の上書きと入力 ack を届ける | x00c5 |
| [s-1206](../slices/wire-protocol/s-1206-cell-frame-per-cell-sequence.md) | セルごとの連番と購読者のいないフレーム生成の省略 | x0107, s-1205 |
| [s-1207](../slices/relay/s-1207-wt-gateway-nonblocking-driver.md) | wt-gateway のブロッキング処理を分離する | x0163 |
| [s-1208](../slices/relay/s-1208-wt-gateway-inprocess-crypto.md) | wt-gateway の暗号処理をプロセス内に移す | x0158 |
| [s-1248](../slices/relay/s-1248-wan-transport-baseline.md) | 隔離した回線で音声・入力・空間同期の TLS/TCP 基準を取る | s-1114 |
| [s-1209](../slices/wire-protocol/s-1209-zenoh-delivery-class-qos.md) | 配信クラスに合わせた Zenoh QoS | s-1205, s-1238, s-1248 |
| [s-1210](../slices/relay/s-1210-zenoh-quic-mixed-reliability.md) | Zenoh の TLS/TCP・QUIC Stream・混合配送を比較する | s-1209 |
| [s-1247](../slices/relay/s-1247-wan-transport-decision.md) | 実 WAN の体感と運営コストで採否を決める | s-1210 |
| [s-1211](../slices/wire-protocol/s-1211-split-edit-propose-commit-keys.md) | 編集の提案と確定のキーを分ける | s-942 |
| [s-1212](../slices/wire-protocol/s-1212-compact-frame-delta-pose.md) | FrameDelta のポーズ表現を小さくする | s-899 |
| [s-1213](../slices/onboarding/s-1213-local-host-client-transport.md) | 同じ PC 上の client と host をローカル経路でつなぐ | — |
| [s-1214](../slices/relay/s-1214-relay-agent-forwarded-client-ip.md) | relay-agent のレート制限で実際の接続元 IP を使う | — |

### クライアントと描画

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1215](../slices/rendering/s-1215-xr-scene-sync-and-swapchain-release.md) | XR の描画同期を Desktop とそろえ、GPU 待ちをなくす | — |
| [s-1216](../slices/rendering/s-1216-world-draw-instancing-and-culling.md) | ワールド描画のインスタンシングと視錐台カリング | s-1215 |
| [s-1217](../slices/onboarding/s-1217-async-room-session-flow.md) | ルーム接続まわりの待ちを UI スレッドから外す | — |
| [s-1218](../slices/rendering/s-1218-client-contiguous-pose-table.md) | クライアントのポーズ管理を連続配列にする | s-1094 |
| [s-1181](../slices/rendering/s-1181-pending-mesh-shared-ownership.md) | pending mesh の複製を抑える | s-1094 |
| [s-1219](../slices/dash-ui/s-1219-dash-uix-single-path.md) | Dash の描画とヒット判定を 1 つの経路にまとめる | s-1120 |
| [s-1220](../slices/dash-ui/s-1220-tier2-text-shaping-cache.md) | テキストのシェーピング結果をキャッシュする | — |
| [s-1221](../slices/rendering/s-1221-texture-mipmaps-and-compression.md) | テクスチャの mipmap と圧縮テクスチャ | s-1102 |
| [s-1222](../slices/onboarding/s-1222-web-guest-typed-pose-buffer.md) | Web Guest のポーズを型付き配列で渡す | x0165 |
| [s-1223](../slices/rendering/s-1223-shared-renderer-for-webgpu.md) | 描画の共通化と WebGPU 対応 | s-1222, s-1216 |
| [s-1224](../slices/onboarding/s-1224-host-supervisor-pipe-ipc.md) | HostSupervisor の IPC をパイプ経由にする | — |

### Elixir と永続化

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1225](../slices/assets/s-1225-assets-streaming-blob-io.md) | blob の入出力をストリーム処理にする | — |
| [s-1226](../slices/assets/s-1226-assets-direct-object-upload.md) | オブジェクトストレージへの直接アップロード | s-1225 |
| [s-1227](../slices/server-foundation/s-1227-world-save-patch-indexed-apply.md) | シーン保存のパッチ適用を索引化する | s-1104 |
| [s-1228](../slices/assets/s-1228-vcs-push-incremental-graph.md) | VCS push の履歴探索を差分だけにする | x00cc |
| [s-1229](../slices/assets/s-1229-vcs-object-binary-port.md) | VCS オブジェクト検証の Port 受け渡しを直す | x00c9 |
| [s-1230](../slices/server-foundation/s-1230-world-scene-storage-split.md) | シーンを rooms 行から分離する | s-1200 |
| [s-1231](../slices/assets/s-1231-assets-sqlite-immediate-transactions.md) | assets-server の書き込みトランザクションを immediate にする | — |
| [s-1232](../slices/server-foundation/s-1232-persistence-layer-consolidation.md) | 永続化層と認可の置き場所を整理する | s-1230 |
| [s-1233](../slices/server-foundation/s-1233-catalog-social-batch-check.md) | ルーム一覧の社交関係チェックを一括化する | s-1124 |
| [s-1234](../slices/server-foundation/s-1234-otp-hot-path-key-reads.md) | 鍵と JWKS の読み出しを直列処理から外す | — |
| [s-1235](../slices/server-foundation/s-1235-world-zenohex-opt-in.md) | 使われていない zenohex アダプターを止める | x006a |
| [s-1236](../slices/server-foundation/s-1236-auth-argon2-concurrency-limit.md) | Argon2 の同時実行を制限する | — |
| [s-1237](../slices/relay/s-1237-inprocess-mtls-cert-issuance.md) | mTLS 証明書の発行をプロセス内処理にする | — |

### シミュレーション

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1238](../slices/code-hygiene/s-1238-host-tick-loop-hygiene.md) | host の tick ループを整理する | s-1122 |
| [s-1239](../slices/code-hygiene/s-1239-shared-sim-simd-layout-decision.md) | shared-sim の SIMD の扱いを決める | s-1096, s-1202 |

### 周辺コンポーネント・依存・ビルド

| スライス | 内容 | 依存 |
|:---|:---|:---|
| [s-1240](../slices/ai-server/s-1240-ai-local-resident-worker.md) | ローカル推論を常駐する Rust ワーカーに整理する | s-1000, s-1002 |
| [s-1241](../slices/code-hygiene/s-1241-shared-rust-infra-crate.md) | JWKS キャッシュと metrics サーバーを共通化する | s-1207 |
| [s-1242](../slices/code-hygiene/s-1242-rust-major-dependency-upgrades.md) | 古い主要な Rust 依存を更新する | — |
| [s-1243](../slices/code-hygiene/s-1243-ci-coverage-and-locked-release-builds.md) | CI の対象を広げ、配布ビルドを固定する | — |
| [s-1244](../slices/code-hygiene/s-1244-tech-choices-doc-refresh.md) | 技術選定の文書を現在の構成に合わせる | — |

進捗は各スライスの `status` のみを正本とし、本書には転記しない。

← [目次](../README.md)
