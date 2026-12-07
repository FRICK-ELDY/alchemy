# Alchemy — マイナス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-07）

> 評価対象コミット: `85d06e2`（当時の fix/497 の HEAD・#497 修正直後。現在の `main` `5194ee1` と同一ツリー）。前回（自系統）`1e4937e` から 282 コミット（x010d〜x0154 のスライス + #352〜#509 の不具合修正）、514 ファイル・+70.1k / -6.5k 行。
> 全項目は当日コードを直接読み、必要なものはローカルで実行して確認した。第2評価者（`gpt/`）の文書と当日まとめ系は参照していない。
> 前回からの継続項目には「継続」、一部解消は「部分解消」、今回新たに見つけたものには「新規」と付記する。前回 9 件の再判定は総合レポートの回帰表を参照。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

| ブロック | 観点 | 小計 | 前回 |
|:---|:---|---:|---:|
| 運営側コア | auth-server | 0 | -2 |
| 運営側コア | assets-server | 0 | 0 |
| 運営側コア | world-server | 0 | -1 |
| 共通契約 | protocol/ | 0 | 0 |
| 共通契約 | client/shared-sim | 0 | 0 |
| ホスト端末 | client/host-server | 0 | -1 |
| ホスト端末 | client/app（音声クレート・HostSupervisor 含む） | -3 | -4 |
| ホスト端末 | launcher/ | 対象外（退役） | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent | 0 | 0 |
| 横断 | テスト戦略 | -1 | -1 |
| 横断 | 可観測性 | 0 | 0 |
| 横断 | エラーハンドリング | 0 | 0 |
| 横断 | 変更容易性・保守性 | -1 | -1 |
| 横断 | 開発者体験（DX） | -1 | -1 |
| 横断 | セキュリティ・配布可能性 | 0（Custom 接続の平文は client/app で計上） | 0 |
| 横断 | プロジェクト全体設計 | -1 | -1 |
| | **合計** | **-7** | **-12** |

---

## 技術評価層 — 運営側コア

### auth-server

（当日の新規マイナスなし。前回 -2 の Dispatcher タイマー増殖は x0111 で closed。`ash 3.39.1` の当日アドバイザリによる `mix hex.audit` 失敗は、悪用経路が無いことを確認したうえで減点しない。総合レポートの CI 節を参照。）

### assets-server

（当日の新規マイナスなし。）

### world-server

（当日の新規マイナスなし。前回 -1 の kick 対象 active host の lease 残存は x010e で closed。）

---

## 技術評価層 — 共通契約層

### protocol/

（当日の新規マイナスなし。`PROTOCOL_PIN` は `alchemy-protocol/0.27.0-x0149`（`lib.rs` L101）。）

### client/shared-sim

（当日の新規マイナスなし。#504 の SparseSet メモリ肥大は同期間に修正済みで、`HashMap` 索引 + dense pack に変わった。）

---

## 技術評価層 — ホストユーザー端末

### client/host-server

（当日の新規マイナスなし。前回 -1 の live despawn 失敗時のずれは x0110 で closed。）

### client/app

- **Custom 接続は、ループバック以外のホストでも既定で平文 `http://` / `tcp/` に展開し、パスワード・refresh token・Room Token・音声通報クリップを警告なしに平文で送る（新規）** `-2`
  > x0126〜x0129 で Step1 に Custom 接続・Recent プロファイル・Advanced 個別指定が入った。展開の正本 `expand_custom`（`operator_prefs.rs` L159-229）は、スキーム無しのホスト名（例: `myserver.example.net`）や `host:port` を **無条件に** `http://{host}:4002` / `tcp/{host}:7447` に展開する（L203-207, L212-228）。ループバック・LAN かどうかの判定は無く、`https://` を明示したときだけ TLS になる。
  > ログイン（`session_flow.rs` L443-453 の `auth::login(&auth_url, &identifier, &password, …)`）・登録・refresh、world の `/tokens`（Room Token と Room 鍵を返す）、x0153 の音声通報アップロードは、すべてこの URL にそのまま向かう。client 側に「平文 HTTP で資格情報を送ろうとしている」ことを検出・警告・拒否する箇所は無い（`client/app/src` を `insecure|plaintext|require_https` で検索して該当 0 件）。trust-boundary にも client → auth / world の輸送路の行が無い。Zenoh の中身は Room 鍵 AEAD で守られるが、その鍵を配る HTTP が平文なら意味が薄れる。
  > Matrix の Element は `http://` のホームサーバーに警告を出し、Mastodon 系クライアントは https 以外を拒否するのが一般的。前回の最大の弱点（XR キーボードの資格情報漏えい）を丁寧に閉じた直後に、別の資格情報経路が既定で平文になっている。Custom はユーザーが選ぶ経路で、ローカル開発では http が必要なので -3 ではなく -2 とする。
  > 改善方針: (1) `expand_custom` はループバック（`127.0.0.0/8`・`::1`・`localhost`）と RFC1918 / リンクローカルだけを http 既定にし、それ以外のスキーム無し入力は `https://` に展開する。(2) 非ループバックの `http://` 明示時は Connect 前に確認ダイアログを出し、ログイン・音声通報の送信前にも同じ判定を通す（純関数 `endpoint_is_cleartext_remote` を切り出してテスト）。(3) trust-boundary に「client → auth / world の輸送（Official は TLS 固定・Custom の平文はユーザー明示時のみ）」の行を足す。
  > 対象ファイル: `client/app/src/operator_prefs.rs`（L159-229）, `client/app/src/surface/desktop/session_flow.rs`（L443-540）, `.workspace/0_doc/architecture/trust-boundary.md`

- **`system_ui/mod.rs` の肥大が続き、Dash 本体は分割できたが今度は SystemUi が 6,645 行になった（部分解消・継続）** `-1`
  > 閉じた部分: x011a で入力経路の判断が `system_ui/{keyboard_sink, focus, ime}.rs` に切り出され、「どのフォーカス先に何を流すか」は純関数 `plan_keyboard_event`（`keyboard_sink.rs` L27-66）1 か所になった。Desktop の IME ポーリングも `surface/desktop/ime_flow.rs` に移り、`system_ui/dash/mod.rs` は 3,006 → 1,290 行に減った。前回の改善方針はそのとおり実装された。
  > 残件: 同じ期間に `system_ui/mod.rs` は 3,846 → **6,645 行**に増え、本体（`#[cfg(test)]` の手前）も L2127 → **L2828** と約 700 行伸びた。テストも同じファイルに約 3,800 行積まれている。Step1 の接続プロファイル（x0126〜x0129）、Voice UI（x0152）、通報 UI（x0154）、年齢区分 UI（x0148）の配線が `voice_ui.rs` / `report_ui.rs` を作りつつも、状態遷移の本体は `SystemUi` に集まり続けている。`surface/desktop/mod.rs`（2,575 → 2,808 行）、`session_flow.rs`（2,092 → 2,637 行）も増加傾向。
  > 改善方針: `SystemUi` の責務を「画面ごとの状態機械（Step1 / Home / Dash / Report / Voice）」で分け、`mod.rs` は束ねるだけにする。テストは `system_ui/tests/{step1, home, voice, report}.rs` に分ける。目安として本体 1,500 行以下を次の完了条件にする。
  > 対象ファイル: `client/app/src/system_ui/mod.rs`, `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/desktop/session_flow.rs`

### launcher/

（git 管理外・評価対象外。）

---

## 技術評価層 — 転送・公開エッジ

### relay-server / edge / relay-agent

（当日の新規マイナスなし。relay-agent の OpenSSL 版要件の記載ずれは DX で計上。）

---

## 横断評価層

### テスト戦略

- **world の音声署名ベクタテストがコンテナ外の `protocol/testdata` を相対パスで読むため、ローカル CI（Docker）では 3 件必ず FAIL し、GitHub Actions（ホスト実行）とだけ一致する（新規）** `-1`
  > x0149 で入った `World.AudioWireVectorTest` は、Rust が生成した署名ベクタを OTP `:crypto` で検証する良いテスト（strengths 参照）。ただしベクタの場所を `Path.expand("../../../protocol/testdata/audio", __DIR__)`（`audio_wire_vector_test.exs` L8）で解決している。GitHub Actions の World Server CI はリポジトリをそのままチェックアウトしてホストで `mix test` するので通るが、ローカル CI の `ci.sh world` は `world-server/docker-compose.yml` の `.:/app` と `../shared/*` しかマウントしない（`protocol/` はマウントされない）。結果、コンテナ内では `/protocol/testdata/audio/session_pub.hex` が存在せず、当日の診断実行で **437 tests, 3 failures**（3 件ともこの File.Error）になった。
  > x0149 のマージ（2026-12-06）以降、`ci.sh world` は hex.audit を除いても赤い。「ローカル CI がエラーゼロで通過することを前提とする」という横断の前提を崩しており、CI 側では検出できない種類の parity 崩れ。
  > 改善方針: (1) compose に `../protocol/testdata:/protocol/testdata:ro` を足すか、`ci.sh world` の `docker compose run` に同じ `-v` を付ける。(2) テストは `ALCHEMY_PROTOCOL_TESTDATA` 環境変数 → 相対パスの順で解決し、見つからなければ「場所が分からない」と明示して落とす。(3) 同種の「サービス外のファイルを読むテスト」を `rg 'Path.expand\("\.\./\.\./\.\.'` で棚卸しする。
  > 対象ファイル: `world-server/test/world/audio_wire_vector_test.exs`（L8-12）, `world-server/docker-compose.yml`, `.scripts/ci.sh`（L134-143）

### 可観測性

（当日の新規マイナスなし。）

### エラーハンドリング

（当日の新規マイナスなし。）

### 変更容易性・保守性

- **状態表現 4 系統の並走は、引退条件と期日が決まったが、既定 tick の Sheet → Arena 写しはまだ残る（部分解消・継続）** `-1`
  > 閉じた部分: x0116 で `scene_store_sim_arena.md` §9 に「Ring3 化着手 2027-01-31 以降・EpochSheet 引退は 4 条件ゲート・`sim_pages` は 2027-03-31 に delete-or-reaffirm」が書かれ（L450-480）、写しコストは全 tick 壁時計と別のカウンタ `alchemy_host_sheet_arena_sync_*` で測れるようになった（`sim/mod.rs` L32-33, L202-208、`main.rs` L1428-1430）。前回の改善方針（期日の明文化・別カウンタ）はそのとおり。
  > 残件: x0117〜x0119 は planned のままで、既定 host tick は「EpochSheet（f64・Ring3 正本）→ `sync_dirty_sheet_to_arena_work` → SimArena（補助）→ sheet as-is 出版」の二重化を続けている（§9 冒頭が自らそう書いている）。期日が 2027 年 1〜3 月なので「常態化」はまだ確定しないが、正本がどれかを読み手が毎回確かめる状態は変わらない。
  > 改善方針: 期日どおり x0117 を開け、まず `Work` への直接書きを dual-write で入れて sheet との差分をテストで比較する。期日を延ばすなら §9 に理由を書く（黙って延ばさない）。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`, `client/host-server/src/sim/mod.rs`, `.workspace/roadmap/scene_store_sim_arena.md`（§9）

### 開発者体験（DX）

- **前提ツールの記載が実要件に追随していない: x0150 で client のビルドに cmake + C ツールチェーン（Linux は `libasound2-dev`）が要るようになり、relay-agent は OpenSSL 3.4+ が要るのに、README は「Rust stable」「OpenSSL 3+」のまま（新規）** `-1`
  > x0150 の `opus` クレートは `opusic-sys` が同梱 libopus を cmake でビルドする。その要件は `client/Cargo.toml` の承認コメントと `rust-ci.yml` の apt 行（L44-47, L89-92, L117-120）にしか書かれておらず、README の「前提ツール」表（L54-60）、Windows 手順（L34-39）、Linux の apt 例（L64-69）、`.scripts/wsl-setup.sh` のどれにも cmake / C コンパイラ / `libasound2-dev` が無い。新規開発者は `cargo build` の build script 失敗で初めて知ることになる。
  > relay-agent は `openssl x509 -req … -not_before … -not_after`（`lib.rs` L585-615）で証明書を発行する。`-not_before` / `-not_after` は OpenSSL 3.4 以降の x509 オプションだが、README は「OpenSSL 3+ / `-not_after`」（`relay-agent/README.md` L35）としか書いていない。当日、Windows の Git Bash 同梱 OpenSSL 3.2.3 で `ci.sh relay` を走らせると `sign_csr_not_after_matches_ttl_and_forces_cn` が `x509: Extra (unknown) options: "not_before"` で落ちた（GitHub Actions は ubuntu-26.04 の OpenSSL で通過）。発行側は fail-closed なので安全上の問題ではないが、Ubuntu 24.04 既定（3.0 系）の VPS に relay-agent を置くと Allocation が全件失敗する。
  > 改善方針: README の前提表に「cmake・C コンパイラ（Windows は VS Build Tools の C++ ワークロード）・Linux は `libasound2-dev`」「relay-agent / world の mTLS 発行は OpenSSL 3.4+」を足し、`wsl-setup.sh` にも同じ apt を入れる。relay-agent は起動時に `openssl version` を見て 3.4 未満なら明示エラーで止める（テストも同じ判定で skip ではなく失敗理由を出す）。
  > 対象ファイル: `README.md`（L34-69）, `.scripts/wsl-setup.sh`, `relay-agent/README.md`（L35）, `relay-agent/src/lib.rs`（L555-615, L894-913）

### セキュリティ・配布可能性

（Custom 接続の平文送信は client/app で -2 計上。`ash` アドバイザリ（EEF-CVE-2026-137446・LOW）は、auth / world が Ash の generic action と policies を使っていない（`action :` / `policies do` / `authorizers` の検索 0 件）ため悪用経路が無く、依存更新は guardrails 上「人に回す」対象なので減点しない。）

### プロジェクト全体設計

- **「コード実態ベース」を名乗る現行コード地図（`architecture/current/`）が、作成直後に入った音声帯（5 クレート・world の moderation / audit・音声ワイヤ・Port バイナリ）を一切載せていない（新規）** `-1`
  > #467 の `current/README.md` は冒頭で「コード実態ベース（`overview.md` の目標設計とは別物）」と宣言し、01〜12 でクレート・`lib` 配下を地図にしている。ところが当日 `current/` を `audio|voice` で検索すると **0 件**。`client/` には `audio-core` / `audio-io` / `voice-clip` / `voice-bus` / `voice-e2e-probe` の 5 クレートが増え、world には `World.Moderation.*`・`World.Audit.ConnectionAuditLog`・`voice-report-intake` Port、protocol には `audio_wire.rs`（1,654 行）が入ったが、地図の箱にも実行時矢印（`02_runtime_flows.md` の HTTPS / Zenoh / Port）にも出てこない。最後の更新は作成時の 1 コミット（`904a76f`）だけ。
  > 保証表を持つ `trust-boundary.md` / `world-server.md` / `client.md` は同日に正しく更新されている（strengths 参照）ので、漏れは「新しく作った地図をスライス完了条件に入れていない」ことに由来する。実態を名乗る地図が実態とずれると、読み手は目標文書より強く信じてしまうぶん害が大きい。
  > 改善方針: `01_repo_map.md`・`02_runtime_flows.md`・`06_world_server.md`・`07_protocol.md`・`09_client_workspace.md` に音声帯を足す。スライス完了条件（trust-boundary 行の常設と同じ場所）に「クレート / `lib` 直下モジュールを増やしたら `current/` の該当図も更新」を加え、可能なら `client/Cargo.toml` の `members` と `09_client_workspace.md` の箱を突き合わせるスクリプトを `ci.sh` に置く。
  > 対象ファイル: `.workspace/0_doc/architecture/current/`（README・01・02・06・07・09）

前回 -1 の trust-boundary の kick / outbox 行欠落は x0115 で closed（`trust-boundary.md` L83, L92, L141-143）。
