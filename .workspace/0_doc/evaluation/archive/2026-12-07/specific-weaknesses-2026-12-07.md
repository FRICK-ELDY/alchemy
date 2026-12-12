# Alchemy — マイナス点の統合一覧（まとめ / 2026-12-07）

> 第1評価者（[Opus 5.5 詳細](opus/opus-specific-weaknesses-2026-12-07.md)）と第2評価者（[GPT-6.2 Sol 詳細](gpt/gpt-specific-weaknesses-2026-12-07.md)）の独立評価を統合。
> 両者の合計は Opus **-7** / GPT **-13**。採用は **-15**（下表）。採用の考え方は [総合評価](evaluation-2026-12-07.md#スコアの扱い合意相違採用) を参照。
> 採点基準は [evaluation.mdc](../../../.cursor/rules/evaluation.mdc) の「採点基準」に従う。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

---

## 相違と採用の一覧

| # | 項目 | Opus | GPT | 採用 | 判定の根拠 |
|:---:|:---|:---:|:---:|:---:|:---|
| W1 | Custom 接続の平文 `http://` 既定 | -2（新規） | — | **-2** | `operator_prefs.rs` L203-227 で、スキーム無しのホストを無条件に `http://` / `tcp/` に展開することを確認。資格情報が平文で出る |
| W2 | 通報証拠の削除再試行 | — | -2（新規） | **-2** | `voice_reports.ex` L419-428 で、`settle_lost_flip` の `ClipStore.delete` の結果を捨てることを確認。行の消失後は次回 purge が拾えない |
| W3 | OpenSSL 3.4+ 要件（relay-agent の実行時の互換性） | 0（Opus の DX -1 は W12 に計上） | -2 | **-2** | 署名は `x509 -not_before` を使う。GPT の実行時の互換性の指摘を採用。Opus は同じ DX 項目の中で OpenSSL と cmake をまとめて -1 としており、その -1 は W12 側で採用した |
| W4 | 固定 Ash の依存監査ゲート（`hex.audit`）が赤 | 0（減点せず） | -2 | **-1** | 悪用経路は無い（両者一致）。ただし品質ゲートが赤のままなのは事実。依存更新は「人に回す」対象なので重みは中間 |
| W5 | world 音声ベクタテストのローカル Docker CI 失敗 | -1 | -1 | **-1** | 両者一致。`audio_wire_vector_test.exs` が `../../../protocol/testdata` を読み、コンテナにマウントされていない |
| W6 | UI 状態の集中（`system_ui/mod.rs` 6,645 行 / `dash/state.rs`） | -1（部分解消） | -1（部分解消） | **-1** | 両者一致。前回指摘の分割は一部のみ解消。残件は状態本体が肥大 |
| W7 | 状態表現の並走（EpochSheet / SimArena / 編集 ledger / Grab） | -1（部分解消） | -1（open） | **-1** | 両者一致。期日と計測は入ったが、既定 tick の二重化は残る |
| W8 | 「コード実態ベース」現行地図に音声帯が無い | -1（新規） | — | **-1** | `architecture/current/` を `audio\|voice` で検索して 0 件。作成直後の機能が地図に載っていない |
| W9 | 保証表の非保証が実装済み経路を指す（client.md・assets-server.md） | — | -1（新規） | **-1** | 補間・通報 UI・WAN 音声シナリオが「非保証」とされている。文書と実装のずれ |
| W10 | ローカル CAS の読取障害を欠損と区別できない | — | -1（新規） | **-1** | `assets/blobs.ex` L490-552 で、`CAS.read` の失敗を一律 `:not_found` に潰している |
| W11 | オーバーレイ脱スポーンの収束経路（Reject 後の再投影） | 0（closed 判定） | -2（partial） | **-1** | Opus は補償を closed と判定。GPT は Reject 後に正本を再取得する経路が無いと指摘。補償は入っているため中間 |
| W12 | 前提ツールの記載（cmake・C ツールチェーン・`libasound2-dev`） | -1（DX・新規） | — | **-1** | `opusic-sys` のビルドに必要だが README と `wsl-setup.sh` に無い |
| | **採用合計** | **-7** | **-13** | **-15** | |

> 採用合計は「両者の独立指摘の union」を基準に採った。相違がある項目のうち W4・W11 は中間値、W3 は GPT の値を採った（Opus の DX -1 は W12 に計上）。

---

## 運営側コア

### auth-server

（該当なし。Ash の依存監査は W4 として横断で扱う。）

### assets-server

- **ローカル CAS の読取障害が欠損と区別できない** `-1`（W10）
  > DB メタと読取認可が成立した後、`fetch_local` が `CAS.read` の失敗理由を一律 `:not_found` に潰す。恒久的な 404 と一時的な I/O 障害が区別できず、メトリクスも欠損と同じ計上になる。内部理由を分類し、ストレージ障害はリトライ可能な応答として別集計にする。読取認可は維持する。
  > 対象ファイル: `assets-server/lib/assets/blobs.ex`（L490-552）, `assets-server/lib/assets_web/controllers/blob_controller.ex`（L29-67）

### world-server

- **通報の遅延書込を後始末する削除が失敗すると追跡が消える** `-2`（W2）
  > 通常の削除はクリップ→DB 行の順で、ストア削除が失敗すれば行が残るため問題ない。しかし保存と purge が競合し、DB 行が消えた後に完了した PUT を後始末する `settle_lost_flip` の `{:ok, nil}` 分岐（`voice_reports.ex` L419-422）では、`ClipStore.delete` の結果を捨てている。ここで削除が失敗すると、行が無いため次回 purge の対象にならず、追跡が消える。同じ関数の closed 分岐（L424-428）は行が残るので追跡は消えないが、削除結果を捨てている点は同じ。私有バケットが公開されるわけではないが、音声の削除契約と運用回復の問題。削除の再試行情報を永続化するか、書込完了まで墓標を保つ。競合と削除失敗の組み合わせのテストを追加する。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex`（L143-195, L379-430, L472-486）

---

## 共通契約・シミュレーション

### shared-sim・host-server — 状態投影の維持コスト

- **ライブ編集・物理・ホールド・公開投影の同期が複数箇所にまたがる** `-1`（W7）
  > Scene Store・EpochSheet・SimArena・Grab／SlotGraph はそれぞれ責務があり、直ちに一つの型へ統合すべきではない。一方で publish 経路では Sheet→Arena 同期、テレポート印、公開列のコピーが連なり、変更時に追随すべき面が多い。投影間の不変条件を境界に集めることが次の段階。
  > 対象ファイル: `client/host-server/src/live_edit.rs`（L96-144）, `client/host-server/src/sim/mod.rs`（L144-209）, `client/host-server/src/sim/epoch.rs`（L905-970）

---

## ホストユーザー端末

### host-server — Scene Store と描画実行の整合

- **オーバーレイ脱スポーンの成功後に確実な収束経路がない** `-1`（W11）
  > x0110 で正本由来の脱スポーンは sparse 先行になり、オーバーレイも事前検査と XPBD の復元を持つ。ただし world の DELETE・ローカル適用は一つの処理に囲われておらず、共有シーンに行が残る競合では `Reject` とローカル印の解除で終わる。その場で正本を再取得しない。失敗時に対象 ID の共有ビュー・Scene Store・物理を世代付きで再投影する回復経路が必要。定常経路の失敗を示すものではない。
  > 対象ファイル: `client/host-server/src/inventory_despawn.rs`（L299-361, L374-405）, `client/host-server/src/host_loop.rs`（L521-618, L1140-1213）, `client/host-server/src/live_edit.rs`（L681-747）

### client/app — 体験端の資格情報経路

- **Custom 接続は、ループバック以外のホストでも既定で平文 `http://` / `tcp/` に展開する** `-2`（W1）
  > `expand_custom`（`operator_prefs.rs` L159-229）は、スキーム無しのホスト名や `host:port` を無条件に `http://{host}:4002` / `tcp/{host}:7447` に展開する。ループバック・LAN の判定が無い。`https://` を明示したときだけ TLS になる。ログイン・refresh・`/tokens`（Room Token と Room 鍵）・音声通報のアップロードは、すべてこの URL に向かう（`session_flow.rs` L443-453 ほか）。client 側に平文送信の警告も拒否も無く、trust-boundary にも輸送路の行が無い。Matrix の Element は `http://` のホームサーバーに警告を出し、Mastodon 系は https 以外を拒否する。
  > 改善方針: (1) ループバック（`127.0.0.0/8`・`::1`・`localhost`）と RFC1918 / リンクローカルだけ http 既定にし、それ以外のスキーム無し入力は `https://` に展開する。(2) 非ループバックの `http://` 明示時は Connect 前に確認を挟み、純関数（例: `endpoint_is_cleartext_remote`）で判定してテストする。(3) trust-boundary に client → auth / world の輸送路の行を足す。
  > 対象ファイル: `client/app/src/operator_prefs.rs`（L159-229）, `client/app/src/surface/desktop/session_flow.rs`（L443-540）, `.workspace/0_doc/architecture/trust-boundary.md`

- **`system_ui/mod.rs` と Dash 状態の集中が続く** `-1`（W6）
  > 入力経路は `keyboard_sink` / `focus` / `ime` に切り出され、`dash/mod.rs` は 3,006 → 1,290 行に減った。一方、`system_ui/mod.rs` は 3,846 → 6,645 行に増え（本体 L2127 → L2828）、`surface/desktop/mod.rs` と `session_flow.rs` も増加している。`dash/state.rs` でも接続・資格情報入力・入室の状態遷移が一つの可変状態に並ぶ。画面ごとの状態機械に分け、テストを別ファイルに移す。
  > 対象ファイル: `client/app/src/system_ui/mod.rs`, `client/app/src/system_ui/dash/state.rs`（L1217-1333, L1482-1665）, `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/desktop/session_flow.rs`

---

## 転送・公開エッジ

### relay-agent — 互換 mTLS の実行時依存

- **OpenSSL の必要機能が公開前提と揃っていない** `-2`（W3）
  > 署名は `x509 -not_before` と `-not_after` を使うが、README は「OpenSSL 3+」としか書いていない（`relay-agent/README.md` L35）。Windows の Git 同梱 OpenSSL 3.2.3 では `sign_csr_not_after_matches_ttl_and_forces_cn` が失敗した（GitHub Actions の ubuntu-26.04 では 32/32 が通る）。発行側は fail-closed なので安全上の欠陥ではないが、Ubuntu 24.04 既定（3.0 系）の VPS では Allocation が全件失敗する。
  > 改善方針: 互換版と必要フラグを配布・README・CI に明示し、起動時に `openssl version` を確認して未満なら明示エラーで止める。期限や CN の検証は緩めない。
  > 対象ファイル: `relay-agent/README.md`（L35）, `relay-agent/src/lib.rs`（L559-614, L894-912）, `.github/workflows/rust-ci.yml`（L240-265）

---

## 横断評価

### テスト戦略・ローカル CI の再現性

- **world のローカル Docker CI で音声ワイヤ fixture が欠ける** `-1`（W5）
  > `World.AudioWireVectorTest` が `../../../protocol/testdata/audio` を相対パスで読む（`audio_wire_vector_test.exs` L8-12）。GitHub Actions はホストでチェックアウトして通るが、`ci.sh world` は `world-server/docker-compose.yml` で `protocol/` をマウントしないため、3 件が `File.Error` で必ず失敗する（437 件中 3 件）。fixture を読み取り専用でマウントするか、環境変数で解決して未検出時は理由を明示して落とす。同種の「サービス外のファイルを読むテスト」も棚卸しする。
  > 対象ファイル: `world-server/test/world/audio_wire_vector_test.exs`（L8-60）, `world-server/docker-compose.yml`, `world-server/Dockerfile`, `.scripts/ci.sh`（L130-143）

### 依存管理・配布可能性

- **固定 Ash の依存監査ゲートが赤い** `-1`（W4）
  > world と auth の `mix hex.audit` が Ash 3.39.1 の LOW 勧告 `EEF-CVE-2026-137446` で失敗する（`mix.lock`、`.scripts/ci.sh` L86-90 / L136-143）。両者とも generic action と policies を使っておらず、悪用経路は確認されていない。減点の重みは中間にした。影響範囲の確認と修正版への更新は認可に関わるので人に回す。監査ゲートは緩めない。
  > 対象ファイル: `world-server/mix.lock`, `auth-server/mix.lock`, `.scripts/ci.sh`

### 開発者体験（DX）

- **前提ツールの記載が実要件に追随していない** `-1`（W12）
  > x0150 の `opus` クレートは `opusic-sys` が同梱 libopus を cmake でビルドする。cmake・C ツールチェーン・Linux の `libasound2-dev` の要件は `client/Cargo.toml` のコメントと CI の apt 行にしか無く、README の前提表（L54-60）、Windows 手順（L34-39）、Linux 手順（L64-69）、`.scripts/wsl-setup.sh` には無い。新規開発者は build script の失敗で初めて気づく。
  > 対象ファイル: `README.md`（L34-69）, `.scripts/wsl-setup.sh`

### 変更容易性・保守性

（W6・W7 を参照。）

### プロジェクト全体設計

- **「コード実態ベース」の現行地図が、作成直後に入った音声帯を載せていない** `-1`（W8）
  > `architecture/current/` は冒頭で「コード実態ベース」と宣言するが、音声関連のクレート（`audio-core` / `audio-io` / `voice-clip` / `voice-bus` / `voice-e2e-probe`）、world の moderation / audit、音声ワイヤが 1 行も載っていない。保証表を持つ `trust-boundary.md` 等は同日に更新されているので、漏れは「スライス完了条件に現行地図の更新が無い」ことに由来する。
  > 改善方針: `01_repo_map.md`・`02_runtime_flows.md`・`06_world_server.md`・`07_protocol.md`・`09_client_workspace.md` に音声帯を足し、スライス完了条件に現行地図の更新を加える。
  > 対象ファイル: `.workspace/0_doc/architecture/current/`（README・01・02・06・07・09）

- **一部の「非保証」が既に実装済みの経路を指している** `-1`（W9）
  > client の保証表は予測補間と通報 UI・WAN E2E を非保証・後続とするが、コードは補間と所有物予測、通報 UI、WAN の音声バスシナリオを持つ。assets の保証表は Spatial VCS の実装列と別行で Commit／Origin Cert を一括して非保証にしている。保証表は「現行の対象と範囲」と「まだ保証しない UX・運用水準」を分けて書く。
  > 対象ファイル: `.workspace/0_doc/architecture/client.md`（L29-38）, `.workspace/0_doc/architecture/assets-server.md`（L24-42）

---

**弱み採用合計: -15点（12項目）**

- 両者一致: W5・W6・W7（3 件）
- 第1のみ: W1・W8・W12（3 件）
- 第2のみ: W2・W9・W10（3 件）
- 中間採用（相違あり）: W4・W11（2 件）
- GPT の値を採用（相違あり）: W3（1 件。Opus の DX -1 は W12 に計上）
