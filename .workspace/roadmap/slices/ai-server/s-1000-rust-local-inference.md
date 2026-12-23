---
id: s-1000
slug: rust-local-inference
status: done
area: [ai-server, ai-inference, docs]
depends_on: [s-999]
---

# s-1000 — Pure Rust First の別プロセスでローカル CPU 推論を試す

> 対応 Issue: [#1000](https://github.com/FRICK-ELDY/alchemy/issues/1000)

**届ける結果（体感 1 文）:** 運営者は外部サービスや Python を用意せず、手元の小型モデルで試験用の質問を処理し、モデルを外せば推論だけを停止できる。

根拠: [ai-server 設計 §6–8](../../memo/ai-server-plan.md) · 前提: [任意起動と Mock](s-999-optional-mock-service.md)

## 保証する / しない

- **保証する**：実推論は Elixir の VM に組み込まず（NIF 不採用）、同一端末の独立した Rust プロセス（`ai-inference`、Elixir `Port` 接続）に限定する。対象 CPU 構成（`Linux x86_64`）の依存を確認し、固定の試験入力で実際に重みを使った計算を行う。
- **保証しない**：全 OS（Windows / macOS）や GPU への対応、自由対話の品質、OS・BEAM を含む全ソフトウェアの Rust 化。Rust 製であることやプロセス分離だけによる安全性、OS カーネル脆弱性下での絶対的隔離。

## 採用判断（確定）

- **接続方式**: NIF 不採用・Elixir `Port`（4 バイト big-endian 長さ付き UTF-8 JSON、最大 16 KiB、`ai-server` の外部 Hex 依存ゼロ維持）。
- **対象 OS・CPU・配布形態**: `Linux x86_64` 先行・単体バイナリ `ai-inference`（起動設定で実行ファイルパス固定、自動探索禁止）。
- **ライセンス階層**: `ai-inference/` は `ai-server/` と同型の `MPL-2.0`。
- **推論ライブラリ**: `candle-core = 0.11.1` / `candle-transformers = 0.11.1`（`default-features = false`、CPU 専用、`mkl` / `accelerate` / `cuda` / `metal` 等すべて無効）。語彙処理は GGUF 内蔵語彙を純 Rust の ByteLevel BPE で読む（`tokenizers` 既定の C 依存 `onig` を踏まない）。
- **対象 OS の実行制限方式**: `Linux x86_64` 上で `libc` により `setrlimit`（`RLIMIT_CORE=0`, `RLIMIT_FSIZE=0`, `RLIMIT_NOFILE=64`, `RLIMIT_AS=4 GiB`）・`PR_SET_NO_NEW_PRIVS`・Landlock LSM（許可モデルファイル 1 件の `READ_FILE` のみ）・seccomp-bpf（`socket`/`connect`/`bind`/`listen`/`sendto`/`recvfrom`/`execve`/`execveat`/`fork`/`vfork`/`ptrace`/`mount` 等を `EPERM` 遮断）をモデル読込前に不可逆適用する。

## 完了条件

- [x] 対象環境、固定した `Cargo.lock` と feature、直接・推移的依存、ビルド依存、`build.rs`、手続きマクロ、`unsafe`、FFI、リンク先と調査方法を記録する。Python 不要、C/C++ 依存は原則なし。例外は必要性・代替案・影響範囲・承認を記録する。
- [x] モデル一式の出所・利用許諾・版・期待ダイジェスト・サイズ上限を確認する。欠落、破損、想定外の形式・サイズ・実行コード要求は読み込みを拒否する。
- [x] Elixir Port から起動し、固定入力を変えると期待する候補を区別できる実モデル試験を行う。モデル版、試験条件、起動から最初の応答までの時間、再要求時の応答時間、最大メモリを記録する。
- [x] 対象 OS の実行制限で、許可したファイルと親子通信以外へのアクセスを制限する。外部通信・ワールド操作・資格の引き渡しがないことを確認する。
- [x] 入出力・トークン上限の超過を試験する。過負荷、期限切れ、取消、推論不可（子の異常終了など）、形式不正を区別して返す。自動再送や外部 API・Mock への自動切替をせず、次の明示要求で復帰できる。
- [x] 採用した構成と非保証を実装と同じ PR で[現行コード地図](../../../0_doc/architecture/current/README.md)と[信頼境界](../../../0_doc/architecture/trust-boundary.md)へ反映する。

## 依存監査記録（`ai-inference` / `x86_64-unknown-linux-gnu`）

- **調査日 / 環境**: 2026-12-23 / Linux `6.18.58.1-microsoft-standard-WSL2` (`x86_64`) / `rustc 1.99.1`
- **調査方法**: `ai-inference/Cargo.lock` 固定後、`cargo metadata --format-version 1 --filter-platform x86_64-unknown-linux-gnu`・`cargo tree --edges all`・ソース静的スキャン（`\bunsafe\b` / `extern "C"`）・`cargo build --release` + `ldd` を実施。
- **直接依存**: `candle-core 0.11.1` (`default-features = false`), `candle-transformers 0.11.1` (`default-features = false`), `serde 1.0` (`derive`), `serde_json 1.0`, `sha2 0.11.3` (`default-features = false`), `libc 0.2` (`cfg(target_os = "linux")`)。
- **推移的依存総数**: 146 クレート（`cc` / `cmake` / `pkg-config` 等の C/C++ ビルド依存 **0 件**、Python ランタイム不要）。`esaxx-rs 0.1.10` は feature 空（純 Rust）、`tokenizers 0.23.2` は `fancy-regex` のみ（C 製 `onig` なし）。
- **`links` 属性**: `rayon-core 1.13.0`（Rust 内部リンク制御のみでネイティブ C ライブラリなし）。`*-sys` は `linux-raw-sys 0.12.1`（Linux カーネル定数定義のみ）。
- **`build.rs`（27 クレート）**: `ahash`, `constant_time_eq`, `cpufeatures`, `crc32fast`, `crossbeam-{deque,epoch,utils}`, `esaxx-rs`, `getrandom` (0.3/0.4), `libc`, `libm`, `num-traits`, `parking_lot_core`, `paste`, `proc-macro2`, `pulp`, `quote`, `rayon-core`, `rustix`, `rustversion`, `serde`, `serde_core`, `serde_json`, `thiserror`, `zerocopy`, `zmij`（いずれも cfg/rustc 検出用で C/C++ コンパイルなし）。
- **手続きマクロ（17 クレート）**: `bytemuck_derive`, `darling_macro`, `derive_builder_macro`, `dyn-stack-macros`, `macro_rules_attribute-proc_macro`, `monostate-impl`, `paste`, `pastey`, `rustversion`, `seq-macro`, `serde_derive`, `thiserror-impl`, `tracing-attributes`, `yoke-derive`, `zerocopy-derive`, `zerofrom-derive`, `zeroize_derive`。
- **`unsafe` / `extern "C"`**: 推移的クレート 103/146 に `unsafe` 語あり（主に `linux-raw-sys`, `rustix`, `pulp`, `zerocopy`, `libc`, `candle-core`, `gemm` の SIMD/syscall 境界）。`extern "C"` は 17 クレート（システムコール・ABI 宣言）。自前コード `ai-inference/src/` 内の `unsafe` は `src/sandbox/linux.rs` の Linux syscall 呼び出し 7 箇所のみ（安全性根拠コメント付き）。
- **動的リンク先（`ldd target/release/ai-inference`）**: `linux-vdso.so.1`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`, `/lib64/ld-linux-x86-64.so.2` のみ（C/C++ 推論ライブラリ・ネイティブ例外 **0 件**）。
- **ライセンス**: すべて `MIT` / `Apache-2.0` / `BSD-2-Clause` / `Zlib` / `Unicode-3.0` / `Unlicense` / `CC0-1.0` の許容範囲内（`ai-inference/deny.toml` で固定）。

## 承認済みモデル仕様と実モデル計測結果

- **モデル**: `bartowski/SmolLM2-135M-Instruct-GGUF`（ベース: `HuggingFaceTB/SmolLM2-135M-Instruct`）
- **版（コミット）**: `09816acd5d99df7be770d85ea30822623dab342c`
- **ファイル名**: `SmolLM2-135M-Instruct-Q4_K_M.gguf`（GGUF v3 / `general.architecture = llama` / `tokenizer.ggml.model = gpt2`）
- **利用許諾**: `Apache-2.0`
- **サイズ / 上限**: `105,454,432` bytes（100.6 MiB） / 既定上限 `134,217,728` bytes（128 MiB）
- **期待 SHA-256**: `2e8040ceae7815abe0dcb3540b9995eaa1fa0d2ca9e797d0a635ae4433c68c2d`
- **配置方式**: 事前ローカル配置のみ（実行時ダウンロード禁止・シンボリックリンク/特殊ファイル/サイズ超過/SHA-256 不一致/非 `llama` アーキテクチャ/実行コード要求メタデータキーはロード前拒否）。
- **試験条件**: Linux x86_64（WSL2 6.18.58）、release ビルド、`RAYON_NUM_THREADS=4`、Landlock + seccomp-bpf + `setrlimit` 適用下。
- **固定入力の候補区別（4/4 正解）**:
  - `rigid_body: none` → `missing_rigid_body`（入力 60 tok / 出力 1 tok）
  - `rigid_body: unknown` → `rigid_body_unknown`（入力 60 tok / 出力 1 tok）
  - `rigid_body: self` → `check_rigid_body_constraints`（入力 62 tok / 出力 1 tok）
  - `rigid_body: parent` → `check_rigid_body_constraints`（入力 62 tok / 出力 1 tok）
- **応答時間**: 起動→初回応答（コールド、SHA-256 検証＋モデルロード＋推論）**999.6 ms**、再要求（ウォーム）**727.1–760.1 ms**。
- **最大メモリ**: `VmHWM = 263,784 kB`（約 257.6 MiB）、`VmPeak = 777,280 kB`。
- **Elixir Port 実機 E2E**: `elixir:1.19-slim` コンテナから `AiServer.Backend.RustPort` 経由で `ai-inference` + 上記モデルを起動し、3 候補区別・入力トークン上限超過（`input_token_limit_exceeded`）・出力トークン上限超過（`output_token_limit_exceeded`）を確認（`4 tests, 0 failures`）。
