# Alchemy 第2評価者 — 具体的な弱み（2026-12-07）

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 動作はするが設計・品質に軽微な改善余地がある |
| -2 | 重要な機能・設計の欠如。放置すると拡張を阻害する |
| -3 | バグ・クラッシュ・性能劣化を生みうる明確な設計欠陥 |
| -4 | プロジェクトの価値命題・説明責任を損なう重大な欠如 |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥 |

## 運営側コア

### assets-server — ストレージ障害の分類

- **ローカル CAS の読み取り障害が欠損と区別できない** `-1`
  > DB メタと読取認可が成立した後も、`fetch_local` は `CAS.read` の失敗理由を一律 `:not_found` に潰す。利用者には恒久的な 404 と一時的な I/O 障害を区別できず、メトリクスも欠損と同じ計上になる。改善は実ファイル欠損とストレージ障害の内部理由を分類し、後者をリトライ可能な応答・別集計にすること。読取認可と非公開データの扱いは維持する。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex:490-552`、`assets-server/lib/assets_web/controllers/blob_controller.ex:29-67`

### world-server — 通報証拠の保持・削除

- **通報の遅延書込を後始末する削除が失敗すると追跡が消える** `-2`
  > 通常の削除はクリップ→DB 行の順で、ストア削除が失敗すれば行が残る。一方、保存処理と purge／close が競合し、DB 行消失後に完了した PUT を後始末する `settle_lost_flip` では、`ClipStore.delete` の結果を捨てる。ここで削除も失敗すると、行を起点とする次回 purge が拾えない。私有バケットを公開する問題ではなく、音声の削除契約と運用回復の問題。既存 DB に削除再試行情報を永続化するか、書込完了まで削除用の墓標を保ち、ストア失敗を含む競合テストで確認したい。実ストアでの競合再現はしていない。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex:143-195,379-430,472-486`

**小計: +0 / -3 = -3点**

## 共通契約・シミュレーション

### shared-sim・host-server — 状態投影の維持コスト

- **ライブ編集・物理・ホールド・公開投影の同期が複数箇所にまたがる** `-1`
  > Scene Store、EpochSheet、SimArena、Grab／SlotGraph にはそれぞれ責務があり、直ちに一つの型へ統合すべきではない。一方、現行の publish でも Sheet→Arena 同期、テレポート印、公開用列のコピーと回転が連なり、階層や保持の変更に追随すべき面が多い。x0116 の同期計測は改善だが、この維持コスト自体は残る。構造変更の差分と投影間の不変条件を境界に集めるのが次段。実測性能の悪化や個別脱スポーン失敗を重ねて減点してはいない。
  > 対象ファイル: `client/host-server/src/live_edit.rs:96-144`、`client/host-server/src/sim/mod.rs:144-209`、`client/host-server/src/sim/epoch.rs:905-970`

**小計: +0 / -1 = -1点**

## ホストユーザー端末

### host-server — Scene Store と描画実行の整合

- **オーバーレイ脱スポーンの HTTP 成功後に確実な収束経路がない** `-2`
  > x0110 で正本由来の脱スポーンは sparse 先行になり、オーバーレイも事前検査と XPBD の復元を持つ。ただし事前検査・world DELETE・ローカル適用は一つの処理に囲われず、共有シーンに行が残る競合では `Reject` とローカル印の解除で終わり、その場で正本を再取得しない。sparse 反映失敗時の XPBD 復元も world の削除は戻さない。失敗を理由に正本を再取得し、対象 ID の共有ビュー・Scene Store・物理を世代付きで再投影する回復経路を持たせたい。定常経路の失敗を示すものではない。
  > 対象ファイル: `client/host-server/src/inventory_despawn.rs:299-361,374-405`、`client/host-server/src/host_loop.rs:521-618,1140-1213`、`client/host-server/src/live_edit.rs:681-747`

**小計: +0 / -2 = -2点**

## 転送・公開エッジ

### relay-agent — 互換 mTLS の実行時依存

- **OpenSSL の必要機能が公開前提と揃っていない** `-2`
  > README は「OpenSSL 3+」を掲げるが、署名は `x509 -not_before` と `-not_after` の両方を使う。標準のテスト探索で選ばれた Git for Windows の OpenSSL 3.2.3 では引数不明で署名テストが 1 件失敗した。ツール互換性が直接の原因で、明示された動作前提に含まれるツールで動かない点を減点した。互換版と必要フラグを配布・CI で明示し、起動時に必要機能を確認して運用判断を早める。短命期限・強制 CN を緩める対処はしない。world 署名経路の成否をこの結果から推定しない。
  > 対象ファイル: `relay-agent/README.md:35`、`relay-agent/src/lib.rs:559-614,894-912,1637-1691`、`.github/workflows/rust-ci.yml:240-265`

**小計: +0 / -2 = -2点**

## 横断評価

### 依存管理・配布可能性

- **固定 Ash が依存監査ゲートで失敗する** `-2`
  > world と auth の `mix hex.audit` が Ash 3.39.1 の LOW 勧告 `EEF-CVE-2026-137446` で失敗した。これは監査が正常に捕捉したリポジトリ側の依存状態であり、Alchemy の認可を実際に破れるという検証結果ではない。影響範囲の確認と修正版への更新は認可に関わるので人に回し、既存テストと監査を維持したまま両サービスで再実行する。
  > 対象ファイル: `world-server/mix.lock:2`、`auth-server/mix.lock:3`、`.scripts/ci.sh:86-90,136-143`、`.github/workflows/world-server-ci.yml:72`、`.github/workflows/auth-server-ci.yml:70`

### ローカル CI の再現性

- **world のローカル Docker CI で音声ワイヤ fixture が欠ける** `-1`
  > Rust／OTP の共通署名ベクトルを読む 3 件は、Docker では `/protocol/testdata/audio` を要求する。しかし dev stage は Rust バイナリしかコピーせず、ローカル CI も fixture をマウントしないため、テストは `File.Error` になった。ホスト上でリポジトリを checkout する GitHub ジョブとは条件が異なる。fixture を dev／test コンテナへ読み取り専用で供給し、既存の 3 件をそのまま通す。
  > 対象ファイル: `world-server/test/world/audio_wire_vector_test.exs:8-60`、`world-server/Dockerfile:7-40`、`world-server/docker-compose.yml:32-38`、`.scripts/ci.sh:130-143`

### 変更容易性

- **抽出で大幅に改善したが Dash の状態変更境界が広い** `-1`
  > Dash の `mod.rs` は本体約323行、sim と network の `mod.rs` もテストを除くと大きく縮んだため、総行数だけでは再減点しない。残るのは `dash/state.rs` で、画面投影・接続編集・資格情報入力・入室状態遷移が同じ可変状態に並ぶ。Home 入力とセッション進行の更新境界を型または専用メソッド群で分け、Desktop／XR の共有動作は既存テストを残して固定したい。前回の複数 coordinator 指摘をここまでに縮小。
  > 対象ファイル: `client/app/src/system_ui/dash/mod.rs:16-25,324-325`、`client/app/src/system_ui/dash/state.rs:657-758,1217-1333,1482-1665`、`client/host-server/src/sim/mod.rs:67-70,523-524`、`client/host-server/src/network_worker/mod.rs:27-32,59-60`

### 現行設計書の同期

- **一部の「非保証」が既に実装済みの経路を指している** `-1`
  > client の保証表は予測補間と通報 UI／WAN E2E を非保証・後続とするが、コードは補間と所有物予測、通報 UI、WAN の音声バスシナリオを持つ。assets の保証表も Spatial VCS の実装列とは別の行で Commit／Origin Cert を一括して非保証とする。今回修正済みの Spot-Check 表記とは別件。保証表では現行の対象・範囲と、まだ保証しない UX・運用水準を分け、横断スライスの完了時に該当行を更新したい。
  > 対象ファイル: `.workspace/0_doc/architecture/client.md:29-38`、`.workspace/0_doc/architecture/assets-server.md:24-42`、`client/app/src/scene.rs:1013-1049,2602-2691`、`client/app/src/system_ui/dash/report.rs`、`.scripts/smoke-voice-wan-e2e.sh:14-25`、`assets-server/lib/assets/vcs/cert.ex`

**小計: +0 / -5 = -5点**

**弱み合計: -13点（9項目）**
