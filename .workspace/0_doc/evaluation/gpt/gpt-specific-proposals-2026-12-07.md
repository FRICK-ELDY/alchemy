# Alchemy 第2評価者 — 0点提案（2026-12-07）

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

目標に留まる項目は減点対象としない。既存の認証・認可・署名、秘密の保護、品質ゲートは維持する。依存追加や認可・暗号に関わる更新は人に回す。

## 運営側コア

### auth・world — 運用の見通し

- **規約更新時の段階別観測をまとめる** `0`
  > auth の版切替、再同意成功、world の規約不一致拒否を、個人やトークンを含めずに一つの運用ビューで観測できると、通話に入れない原因を版ずれと認証障害に分けられる。Prometheus の既存カウンタを拡張する方針が合う。版一致の門番は変えない。
  > 対象ファイル: `auth-server/lib/auth/accounts.ex:122-195`、`world-server/lib/world_web/controllers/room_controller.ex:345-358,460-491`

- **通報の受付と処理状況を別の運用面にする** `0`
  > 既存の管理コマンドを起点に、監査ログ付きの案件一覧・処理待ち件数・削除再試行滞留を追加する価値がある。証拠の取得には既存の監査を要求し続け、音声の一般公開や自動処罰にはつなげない。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex:109-195`、`world-server/lib/world/release.ex:25-47`

### assets-server — 編集パッケージ

- **読み取り専用の clone／fetch を相互運用の次の単位にする** `0`
  > 現行の CBOR 正本、RepoRead、オブジェクト索引を使い、commit から必要な object を検証付きで取得する。Git の「可変 ref と不変 object」のモデルは比較軸になる。非公開 repo は現在の認可・存在非公開を維持する。
  > 対象ファイル: `assets-server/lib/assets/vcs.ex`、`assets-server/lib/assets/repo_read.ex`、`client/vcs-store/Cargo.toml`

**小計: +0 / -0 = 0点**

## 共通契約・シミュレーション

### protocol・shared-sim — 計測と実行器

- **追跡ワイヤは実測した品質予算から決める** `0`
  > 頭・手・全身の更新頻度、損失時の補間と重要度を切り離して決める。音声や確実配送のクラスを混ぜず、境界値、世代互換、デコード上限をワイヤ契約に置く。まず既存の f64 描画境界で基準測定し、必要な箇所だけ量子化を比較する。
  > 対象ファイル: `protocol/src/lib.rs:965-1045`、`protocol/proto/render_frame.proto:11-56`、`protocol/peer-delivery.md`

- **Dual-AST の最初のスライスは決定的な静的入力に限る** `0`
  > 純粋な式・型検査・計算予算・決定的なサンプルから始める。旧 Elixir NIF の復活ではなく、描画や HTTP と独立した契約としてテストする。任意バイト実行や検証スキップは要らない。
  > 対象ファイル: `.workspace/0_doc/architecture/overview.md:18-25,159-165`、`client/shared-sim/Cargo.toml`

**小計: +0 / -0 = 0点**

## ホストユーザー端末

### host-server・client/app — 段階的な体験改善

- **正常なホスト移譲で何が連続するかを測る** `0`
  > 既存の候補→claim と状態引継ぎを起点に、視点・オブジェクト状態・音声の再接続を別に測る。テストでは中断時間と、一時停止後の正本復帰を測り、0秒移譲を前提にしない。
  > 対象ファイル: `world-server/lib/world/rooms/lease.ex:810-868`、`client/host-server/src/sim/mod.rs:2374-2473`、`client/app/src/host_supervisor.rs:49-55`

- **一時的なアセット障害だけを世代付きで再試行する** `0`
  > ダウンロード失敗を型で分類し、通信やストレージの一時失敗だけを上限付きで再取得する。Leave と世代更新で古い仕事を失効させ、ハッシュ不一致・認可失敗・恒久欠損は自動再試行しない。
  > 対象ファイル: `client/app/src/assets_fetch.rs:30-88,151-172`、`.workspace/0_doc/architecture/client.md:29`

- **実機による音声の品質基準を作る** `0`
  > #497 の仮想バックエンド試験に加え、Windows の代表的な出力切替と長時間通話で復帰秒数、再生欠落、フレーム遅延を採る。実機差のある CPAL と、録音・再生ロジックの自動試験を区別して記録する。
  > 対象ファイル: `client/voice-bus/src/audio.rs:350-480,495-594`

**小計: +0 / -0 = 0点**

## 転送・公開エッジ

### relay — 運用構成と性能

- **WAN 本番構成に適用する ACL 比較を機械化する** `0`
  > 既存の配送 E2E は維持し、本番とテストの role／キー族／方向／操作の差を正規化して、意図した差だけ記録する。タグ検査だけで配送の正しさは推定しない。既存テストを置換しない。
  > 対象ファイル: `.scripts/check-wan-acl-e2e-coverage.sh:2-9,38-55`、`relay-server/config.wan.json5`、`relay-server/config.wan.e2e.json5`

- **TCP 上の音声と空間同期を実運用に近い条件で測る** `0`
  > 制御した環境で、損失時の音声の遅れとフレーム更新の干渉を別系列として採る。セッション増加時の上限を把握してから QoS や QUIC の採用可否を判断する。現行 LAN と WAN の責務は維持する。
  > 対象ファイル: `relay-server/config.wan.json5:23-53,233-269`、`client/voice-e2e-probe/src/main.rs:651-951`

**小計: +0 / -0 = 0点**

## 横断評価

### テスト・開発者体験

- **ベンチの退行判定を機能ゲートから独立させる** `0`
  > 既存の計測では中央値・尾部遅延・割当数をリファレンス環境で時系列化する。許容帯が固まるまでは通知のみ、確度の高いものから専用ゲートにする。既存のテストと lint は変更しない。
  > 対象ファイル: `client/shared-sim/src/spatial.rs:1082-1093,1146-1183`、`client/host-server/src/sim/mod.rs:542-571`、`.github/workflows/rust-ci.yml`

- **Windows のパッケージを最初の相互運用試験対象にする** `0`
  > 生成済み ZIP が clean 環境で直接起動し、Desktop fallback、ローカル host の起動と終了、対応する protocol pin を確認する。Steam／Web／Quest の完成を先取りしない。
  > 対象ファイル: `.github/workflows/windows-release.yml:25-75`、`client/app/src/host_supervisor.rs:242-446`

**小計: +0 / -0 = 0点**

**提案合計: 0点（12項目）**
