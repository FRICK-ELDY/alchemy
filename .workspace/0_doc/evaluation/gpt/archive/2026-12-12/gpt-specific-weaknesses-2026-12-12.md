# Alchemy 第2評価者 — 具体的な弱み（2026-12-12）

| 点数 | 基準 |
|:---:|:---|
| -1 | 動作はするが設計・品質に軽微な改善余地がある |
| -2 | 重要な機能・設計の欠如。放置すると拡張を阻害する |
| -3 | バグ・クラッシュ・性能劣化を生みうる明確な設計欠陥 |
| -4 | 価値命題・説明責任を損なう重大な欠如 |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥 |

`W*` は前回まとめを再判定した項目、`N*` は今回の追加。ランタイムで再現した障害と、コードから特定した未検証経路を区別した。

## 運営側コア

### world-server — 通報証拠の追跡

- **遅延 PUT 後に DB まで失うと削除義務がログにしか残らない（W2）** `-1`
  > 私有クリップの削除だけが失敗する場合は墓標が残り、世代付き削除と次回 purge で回復する。残件は行消失後に DB が利用不能になる場合で、受理 UPDATE が失敗するとログのみ、墓標 INSERT が失敗しても purge に永続的な仕事が残らない。保持元を耐障害化するなら、PUT 前に削除義務を記録し、ストア書込完了／期限を区別して回収する。関連 DB 障害を含む設計確認であり、私有データの流出や本番での再現は主張しない。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex:262-350,517-570`、`world-server/test/world_web/controllers/voice_report_controller_test.exs:906-1021`

**小計: +0 / -1 = -1点**

## 共通契約・シミュレーション

### protocol — 署名済みワイヤの世代整合

- **S24 の Frame 拡張は Protobuf 上で追加的でも署名互換ではない（N1）** `-3`
  > `visual_overrides` を含めた `RenderFrame` を署名前に Prost で再エンコードし、受信側もデコード後の型で再エンコードする。旧スキーマの受信側では新フィールドが落ちるため、新フィールドが埋まった Frame の検証バイトが一致せず、Frame ごと破棄される。S23 マージ `8f42559` にはこのフィールドがなく、S24 マージ `ef76664` にはあるが、両者の PIN は `alchemy-protocol/0.28.0-s562` で同じ。PIN では異版を入口で識別できない。同じ版の CI 通過とは別の静的な互換性欠陥で、異版セッションは今回未実行。PIN を更新して明示的に弾くか、署名ドメインと配信能力を版管理し、旧／新ペアの検証を CI に置く。署名を緩めない。
  > 対象ファイル: `protocol/proto/render_frame.proto:7-36`、`protocol/src/lib.rs:109,1038-1040`、`protocol/src/wire_crypto.rs:83-102`、`client/host-server/src/network_worker/publish/room.rs:227-267`、`client/app/src/bus/frame/mod.rs:217-231`

### shared-sim・host-server — 実行投影

- **SimPatch が結線されたが、投影と失敗処理は一つの境界になっていない（W7）** `-1`
  > S26 は Scene Store の差分を Arena に流し、高い ID を直接 dense row に使わない。一方、ホストが ledger の差分を排出し、別表で remap し、未対応行はスキップする。その後も Sheet→Arena 同期、別のテレポート処理、公開用 Sheet のコピーが並走する。新しい経路と既存の直接適用が同じ構造変更を見たときの不変条件・失敗時の再投影を境界にまとめたい。実測の性能悪化を示す指摘ではない。
  > 対象ファイル: `client/host-server/src/host_loop.rs:1170-1183`、`client/host-server/src/sim/epoch.rs:698-794,1322-1395`

**小計: +0 / -4 = -4点**

## ホストユーザー端末

### host-server — オーバーレイ脱スポーン

- **正本再取得が尽きたときは未収束の追跡がログ止まり（W11）** `-1`
  > Reject 後の GET と世代比較、共有ビュー／Scene Store／XPBD の再投影は実装された。残件は GET 失敗時に共有ビューにも対象が残る場合、または世代が追い越し続けて再試行が尽きる場合で、印を保ったまま警告を出し、以後の install に委ねる。上限つき再取得は妥当なので、打ち切りを観測可能な未収束状態として残し、後続 install と突き合わせると回復性が上がる。
  > 対象ファイル: `client/host-server/src/inventory_despawn.rs:440-481,520-613`、`client/host-server/src/host_loop.rs:1531-1578,2035-2186`

### client/app — UI と共同編集

- **System UI の実装は分割されたが Dash の変更単位は広い（W6）** `-1`
  > クリック／接続／入力／描画更新が別モジュールになり、入口の肥大はほぼ解消した。残る `DashState` は資格情報・接続編集と入室 UI を広い可変状態に置き、接続確認も同じ型へ加わった。画面単位の状態更新とセッション進行の遷移を型で分けると、Desktop／XR の共有挙動を保ちながら変更範囲を狭められる。
  > 対象ファイル: `client/app/src/system_ui/mod.rs:25-45,327-337`、`client/app/src/system_ui/dash/state.rs:273-388,1429-1482`

- **S28 の新しい Hierarchy／採番 API をユーザー経路で使っていない（N2）** `-1`
  > Hierarchy の絞り込みは文字列を設定した状態のテストまでで、検索入力からの設定呼び出しがない。Entity ID の新しい生成関数も本番の CreateNode から呼ばれず、Desktop の送信値は依然 `new_entity_id: 0`。既存の作成は壊れていないが、UI とホストの ACK を通した検索／高 RTT 並列作成の完了条件がテストされていない。既存経路と並行して UI を配線し、短い名前空間・再入室・連番周回では衝突が残る前提で、権威側の割当／再試行を設計する。
  > 対象ファイル: `client/app/src/spatial_lens/extract/mod.rs:397-429`、`client/app/src/spatial_lens/extract/tests.rs:912-924`、`client/app/src/surface/desktop/mod.rs:1806-1849`、`client/shared-sim/src/ids.rs:113-134`

**小計: +0 / -3 = -3点**

## 横断評価

### 依存管理・配布可能性

- **旧 Ash 勧告の解消後、別の固定依存が監査を止めている（N3）** `-2`
  > auth／assets／world で `mix hex.audit` を評価日に実行し、すべて終了コード 1。`decimal 3.2.0` と `hpax 1.1.0` の MEDIUM 勧告が合計4件。world の main CI でも同じ失敗が発生した。旧 Ash 3.39.1 は対象でなく、Alchemy 経由の悪用可能性はこの結果から推定しない。互換版と影響範囲を担当者が確認し、3サービスの lock と監査を揃える。既存ゲートは維持する。
  > 対象ファイル: `auth-server/mix.lock`、`assets-server/mix.lock`、`world-server/mix.lock`、`.github/workflows/auth-server-ci.yml:70`、`.github/workflows/assets-server-ci.yml:68`、`.github/workflows/world-server-ci.yml:72`、[World Server CI の失敗](https://github.com/FRICK-ELDY/alchemy/actions/runs/48880099498)

**小計: +0 / -2 = -2点**

**弱み合計: -10点（7項目）**
