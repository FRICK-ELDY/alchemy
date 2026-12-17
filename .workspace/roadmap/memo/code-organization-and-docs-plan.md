# Alchemy メモ — Elixir / Rust コード整理（肥大化ファイル分割）＆ ドキュメント化実施計画

* **種別**: `memo/` 作業計画（一時メモ）
* **日付**: 2026-12-17
* **関連ルール**: [`.cursor/rules/implementation.mdc`](../../../.cursor/rules/implementation.mdc) · [`.cursor/skills/rust-best-practices/SKILL.md`](../../../.cursor/skills/rust-best-practices/SKILL.md)
* **関連ドキュメント**: [`.workspace/0_doc/architecture/current/README.md`](../../0_doc/architecture/current/README.md)
* **完了条件**: 本メモ記載の作業をすべて終えた後、**本ファイル（`code-organization-and-docs-plan.md`）を削除することをもって完了とする**

---

## 1. 目的と方針

1. **肥大化した Rust / Elixir ファイルを保証・責務単位で分割する**
   - 変更影響範囲の局所化・レビュー性向上・認知負荷の軽減。
2. **ExDoc（HexDocs 形式 HTML）および rustdoc による開発者向けドキュメントを整備する**
   - 用途はローカル閲覧および GitHub Pages 等の開発者向け静的 HTML 公開（Hex.pm 公開は現時点で目的としない）。
3. **既存アーキテクチャ文書との役割分担**
   - `.workspace/0_doc/architecture/`：システム全体の地図・プロセス間接続・信頼境界・保証表（俯瞰の正本）
   - `ExDoc` / `rustdoc`：モジュール・関数・型レベルのコード直結リファレンス（コード変更と同時に最新化）

---

## 2. 分割・ドキュメント化の共通ルール

詳細規約は [`.cursor/rules/implementation.mdc`](../../../.cursor/rules/implementation.mdc) に反映済み。本作業では以下を徹底する。

### 共通の PR 運用ルール
- **1 PR ＝ 1 モジュール群の分割＋doc 整備**とし、機能追加・仕様変更を混ぜない。
- **公開 API を原則維持**する（Elixir はファサード維持、Rust は `mod.rs` から個別 `pub use`）。
- **既存テストのケース・アサーションを改変・削除せず全通過**させることを各 PR の完了条件とする（テスト削除や緩和は禁止。ファイル移動に伴う import / 参照の追従は許容）。
- **各 PR で `.workspace/0_doc/architecture/current/` の該当地図を確認**し、構成・接続が変わる場合は同じ PR で更新する（[現行コード地図の更新先](../../0_doc/architecture/current/README.md#この地図を更新するとき)に従う）。分割のみで構成・接続が変わらない PR は「architecture/ 更新: 不要（理由: 構成・接続・保証に変化なし）」と明記する。
- **新規依存追加（`:ex_doc` 等）** は `guardrails.mdc` に従い人間承認を経て追加する。

### Rust 分割の基準
- 保証・ユースケース別で分ける（`utils.rs` / `helpers.rs` / `types.rs` / `errors.rs` 禁止）。
- 非リーフの `mod.rs` / `lib.rs` は `mod` 宣言・個別 `pub use`・`//!` doc の配線専用にする。
- ディレクトリ形式は `foo/mod.rs` で統一する。
- 肥大化した `#[cfg(test)] mod tests` は `tests.rs` に外出しする（公開 API テストは `tests/`）。
- 巨大な `impl` ブロックは振る舞いごとにサブモジュールへ分散する。

### Elixir 分割の基準
- コンテキスト／ドメイン層は既存モジュールをファサードとして維持し、サブモジュールへ委譲（`defdelegate` 等）。
- Controller は `router.ex` のエンドポイント URL を維持したままドメイン／リソース単位で分割する。
- `@moduledoc` に保証・非保証を明記し、公開関数に `@doc` / `@spec` を揃える。

---

## 3. 肥大化ファイルの棚卸し（2026-12-17 時点の実測）

### 3.1 Rust（主な対象：2,000 行超）

| 状態 | ファイル | 総行数 | 内訳目安（本体 / テスト） | 分割の切り口 |
|:---:|:---|---:|---|---|
| [x] | `client/host-server/src/sim/mod.rs` | 4,790 | 本体 ~1,568 / tests ~3,220 | **パイロット完了**：`tests.rs` (3,202) 外出し＋`lifecycle.rs` (743) / `projection.rs` (274) / `query.rs` (217) へ分割（`mod.rs` 367 行） |
| [x] | `client/host-server/src/edit.rs` | 5,215 | 本体 ~2,960 / tests ~2,255 | **Wave 1 完了**：`edit/` 化（`mod.rs` 703 / `acl.rs` 225 / `ops.rs` 972 / `prefab_batch.rs` 753 / `save.rs` 367 / `tests.rs` 2,244） |
| [x] | `client/host-server/src/live_edit.rs` | 3,551 | 本体 ~2,650 / tests ~900 | **Wave 2 完了**：`live_edit/` 化（`mod.rs` 431 / `commit_log.rs` 173 / `leases.rs` 228 / `snapshot.rs` 471 / `ops.rs` 520 / `mirrors.rs` 780 / `transport.rs` 155 / `tests.rs` 900） |
| [x] | `client/host-server/src/host_loop.rs` | 2,900 | 本体 ~2,000 / tests ~900 | **Wave 2 完了**：`host_loop/` 化（`mod.rs` 285 / `gate_pose.rs` 251 / `tick.rs` 1,127 / `edit_apply.rs` 453 / `tests.rs` 846） |
| [x] | `client/app/src/surface/xr/core.rs` | 4,888 | 本体 ~3,305 / tests ~1,580 | **Wave 3 完了**：`core/` 化（`mod.rs` 118 / `laser.rs` 333 / `grab_scale.rs` 555 / `frame.rs` 2,205 / `ui_sync.rs` 186 / `tests.rs` 1,580） |
| [x] | `client/app/src/surface/desktop/mod.rs` | 4,615 | 本体 ~4,154 / tests ~460 | **Wave 3 完了**：`desktop/` 分割（`mod.rs` 176 / `gpu.rs` 442 / `app_frame.rs` 1,697 / `grab_laser.rs` 646 / `winit_handler.rs` 1,123 / `run.rs` 193 / `tests.rs` 465） |
| [x] | `client/app/src/spatial_lens/extract/mod.rs` | 3,752 | ほぼ本体（`tests.rs` 別 1,207） | **Wave 3 完了**：`extract/` 分割（`mod.rs` 43 / `state.rs` 1,590 / `bindings.rs` 496 / `layout.rs` 937 / `inspector_fields.rs` 787 / `tests.rs` 1,226） |
| [x] | `client/app/src/scene/mod.rs` | 3,534 | ほぼ本体（`tests.rs` 別 1,770） | **Wave 3 完了**：`scene/` 分割（`mod.rs` 57 / `pose_uniforms.rs` 774 / `shared_state.rs` 2,494 / `mesh_gpu.rs` 279 / `gpu.rs` 1,767 / `tests.rs` 1,782） |

※ 次点（2,000〜2,800 行台・余力または関連変更時に順次整理）：
- [ ] `client/app/src/surface/desktop/session_flow.rs` (2,833)
- [ ] `client/app/src/spatial_lens/inspector_edit.rs` (2,776)
- [ ] `client/app/src/spatial_lens/gpu.rs` (2,675)
- [ ] `client/ui-core/src/builder.rs` (2,523)
- [ ] `client/shared-sim/src/scene_store/store.rs` (2,505)
- [ ] `client/app/src/bus/frame/mod.rs` (2,420)
- [ ] `client/app/src/system_ui/dash/state.rs` (2,395)
- [ ] `client/app/src/bus/edit.rs` (2,047)
- [ ] `protocol/src/lib.rs` (2,037)
- [ ] `client/app/src/operator_prefs.rs` (2,032)
- [ ] `client/app/src/voice_report.rs` (2,011)

### 3.2 Elixir（主な対象：650 行超）

| 状態 | ファイル | 行数 | 分割の切り口 |
|:---:|:---|---:|---|
| [x] | `world-server/lib/world/rooms/scene.ex` | 1,658 | **パイロット完了**：ファサード維持のまま `Scene.Storage` (373) / `Scene.Save` (273) / `Scene.SavePatches` (767) へ分割（`scene.ex` 453 行） |
| [x] | `world-server/lib/world_web/controllers/room_controller.ex` | 1,421 | **Wave 1 完了**：`room_controller.ex` (586) / `room_host_controller.ex` (153) / `room_scene_controller.ex` (437) / `room_place_controller.ex` (217) / `room_auth_helpers.ex` (168) へ分割 |
| [x] | `world-server/lib/world/rooms/lease.ex` | 1,067 | **Wave 2 完了**：ファサード維持のまま `lease.ex` (516) / `Lease.Succession` (509) / `Lease.HostGeneration` (172) へ分割 |
| [x] | `world-server/lib/world/rooms/room_key.ex` | 991 | **Wave 2 完了**：ファサード維持のまま `room_key.ex` (308) / `RoomKey.DenyList` (475) / `RoomKey.PolicyRotate` (343) へ分割 |
| [x] | `assets-server/lib/assets/vcs/push.ex` | 962 | **Wave 3 完了**：ファサード維持のまま `push.ex` (108) / `Push.Validation` (572) / `Push.Writer` (334) へ分割 |
| [x] | `assets-server/lib/assets/vcs/cert.ex` | 914 | **Wave 3 完了**：Schema＋ファサード維持のまま `cert.ex` (321) / `Cert.Issuance` (456) / `Cert.Verify` (254) へ分割 |
| [x] | `world-server/lib/world/moderation/voice_reports.ex` | 783 | **Wave 3 完了**：ファサード維持のまま `voice_reports.ex` (312) / `VoiceReports.Intake` (296) / `VoiceReports.Purge` (244) へ分割 |

※ 次点（650〜750 行台・必要に応じて整理）：
- [ ] `assets-server/lib/assets/vcs.ex` (750)
- [ ] `world-server/lib/world/rooms.ex` (742)
- [ ] `assets-server/lib/assets/blobs.ex` (735)
- [ ] `auth-server/lib/auth/accounts.ex` (688)
- [ ] `assets-server/lib/assets/prefab/payload.ex` (675)

---

## 4. Elixir × Rust 並行実施手順

Elixir と Rust はビルド・テスト・CI ワークフローが独立しているため、Phase 0 の足場作り以降は **2 レーン並行**（別ブランチ／必要に応じて `git worktree`）で進める。

```mermaid
flowchart LR
  P0["Phase 0: ルール改定<br/>& ExDoc/rustdoc 足場"]
  P0 --> P1E["Phase 1 (Elixir パイロット)<br/>World.Rooms.Scene"]
  P0 --> P1R["Phase 1 (Rust パイロット)<br/>host-server sim/mod.rs"]
  P1E --> P2W1E["Wave 1 (Elixir)<br/>RoomController"]
  P1R --> P2W1R["Wave 1 (Rust)<br/>host-server edit.rs"]
  P2W1E --> P2W2E["Wave 2 (Elixir)<br/>lease.ex / room_key.ex"]
  P2W1R --> P2W2R["Wave 2 (Rust)<br/>live_edit.rs / host_loop.rs"]
  P2W2E --> P2W3E["Wave 3 (Elixir)<br/>assets vcs/* / voice_reports"]
  P2W2R --> P2W3R["Wave 3 (Rust)<br/>xr/core / desktop / extract / scene"]
  P2W3E --> P3["Phase 3: 全アプリ ExDoc 横展開<br/>& GitHub Pages 自動公開"]
  P2W3R --> P3
```

### Phase 0：足場とルール整備（直列・最初に実施）
- [x] `.cursor/rules/implementation.mdc` に Rust / Elixir のモジュール分割・ドキュメント規約を反映
- [x] 人間承認（2026-12-17）のもと `world-server/mix.exs` に `{:ex_doc, "~> 0.34", only: :dev, runtime: false}` を導入し、`docs/0`（`groups_for_modules` / `extras` / `nest_modules_by_prefix` / `source_url_pattern`）を設定。`mix docs --warnings-as-errors` が exit 0、`mix test` 481 件・`mix credo --strict`・`mix format --check-formatted` 通過（詳細は下記「Phase 0 結果」）
- [ ] Rust 対象で `cargo doc --no-deps` の現状警告を棚卸し（protocol / relay-agent / wt-gateway は計測済み。`client/` は一部のみ計測、残りは下記ブロッカー参照）

#### Phase 0 結果（2026-12-17）

**Elixir（world-server）**

- `mix docs` の初回実行では警告行 11 件（ExDoc が同一警告を 2 回ずつ出力するため、一意な警告は 6 件）。内訳は (a) README の `../.workspace/...` 相対リンク（extras 外として扱われる）1 件、(b) `@moduledoc false` の `World.Rooms.Internal` を指す参照 1 件、(c) 非公開の `World.Application.start/2` を指す参照 1 件、(d) 型 `sample_message/0` を `t:` 接頭辞なしで参照して関数として解決された Zenoh 系 3 件（3 ファイル）。
- ドキュメント文字列のみ修正（README は GitHub 絶対 URL に変更、Zenoh 系は型参照 `t:...sample_message/0` に統一、非公開モジュールへのリンクは平文化）し、警告 0 件で `mix docs --warnings-as-errors` が通過。
- 生成物 `doc/` は `.gitignore` 済み。サイドバー分類・ソースリンクが HTML に反映されていることを確認。
- `mix.lock` は `ex_doc` 本体 1 件と推移的依存 5 件（`earmark_parser` / `makeup` / `makeup_elixir` / `makeup_erlang` / `nimble_parsec`）、計 6 件の追加のみ（既存依存の更新なし）。

**Rust（`cargo doc --no-deps` の現状警告）**

| 対象 | 結果 | 警告（`warning:` 行、概算） |
|:---|:---|---:|
| `protocol/`（lib + bin） | 計測済み | 8（`broken_intra_doc_links`） |
| `relay-agent/` | 計測済み | 1（`broken_intra_doc_links`） |
| `wt-gateway/` | 計測済み | 3（`broken_intra_doc_links`） |
| `client/`（opus 非依存の crate のみ） | 計測済み | 22（`private_intra_doc_links` 14 / `broken_intra_doc_links` 8） |
| `client/`（`alchemy-audio-io` / `alchemy-voice-bus` / `client` / `voice-e2e-probe`） | **未計測** | — |

- **ブロッカー**: 上記 4 crate は `opusic-sys`（`opus` 経由）のビルドスクリプトで失敗する。cmake は導入済みだが、MSVC の `cl.exe` が簡単なテストプログラムをコンパイルできず（`CMake Error: The C compiler ... is not able to compile a simple test program`）、この開発機の C ツールチェーン設定の問題と推定される。repo 側の変更では解消しないため、CI（Linux 等）または C ツールチェーン修復後に計測する。
- Phase 0 は棚卸しのみとし、Rust の警告修正は Phase 1 以降の各 PR で扱う。

### Phase 1：パイロット分割（Elixir / Rust 1 本ずつ並行）
- [x] **Elixir パイロット**: `world-server/lib/world/rooms/scene.ex` をファサード維持のまま `Scene.Storage` / `Scene.Save` / `Scene.SavePatches` へ分割＋`@moduledoc` / `@doc` 整備＋`mix docs --warnings-as-errors`・`mix test` 481 件通過
- [x] **Rust パイロット**: `client/host-server/src/sim/mod.rs` の `tests.rs` 外出し＋`lifecycle` / `projection` / `query` サブモジュール化＋`//!` doc 整備＋`cargo clippy`・`cargo test -p host-server` (294 passed)・`cargo doc` 確認
- [ ] パイロットの HTML 生成物を確認し、サイドバー分類・粒度・doc 記述テンプレートを確定

### Phase 2：ドメインのペアで本丸を並行分割
- [x] **Wave 1（シーン編集・ルーム API）**
  - [x] Elixir: `world-server/lib/world_web/controllers/room_controller.ex`（5 ファイルへドメイン別分割＋`mix docs`・`mix test` 481 件通過）
  - [x] Rust: `client/host-server/src/edit.rs`（`edit/` 6 ファイルへ分割＋`cargo clippy`・`cargo test` 294 件通過）
- [x] **Wave 2（リース・鍵・ライブ編集・ホストループ）**
  - [x] Elixir: `world-server/lib/world/rooms/lease.ex`（3 ファイルへ分割）, `room_key.ex`（3 ファイルへ分割）＋`mix docs`・`mix test` 481 件通過
  - [x] Rust: `client/host-server/src/live_edit.rs`（`live_edit/` 8 ファイルへ分割）, `host_loop.rs`（`host_loop/` 5 ファイルへ分割）＋`cargo clippy`・`cargo test` 294 件通過
- [x] **Wave 3（VCS・モデレーション / クライアント XR・Desktop・描画）**
  - [x] Elixir: `assets-server/lib/assets/vcs/push.ex`（3 ファイルへ分割）, `cert.ex`（3 ファイルへ分割）＋`mix test` 261 件通過、`world-server/lib/world/moderation/voice_reports.ex`（3 ファイルへ分割＋`mix docs`・`mix test` 481 件通過）
  - [x] Rust:
    - [x] `client/app/src/surface/xr/core.rs`（`core/` 6 ファイルへ分割＋`cargo clippy`・`cargo test -p client` 1,040 件通過）
    - [x] `client/app/src/surface/desktop/mod.rs`（`desktop/` 7 ファイルへ分割＋`cargo clippy`・`cargo test -p client` 1,040 件通過）
    - [x] `client/app/src/spatial_lens/extract/mod.rs`（`extract/` 5 ファイルへ分割＋`cargo clippy`・`cargo test -p client` 1,040 件通過）
    - [x] `client/app/src/scene/mod.rs`（`scene/` 4 ファイルへ分割＋`cargo clippy`・`cargo test -p client` 1,040 件通過）
- [ ] （任意）次点リストのファイルのうち引き続き肥大化しているものを整理

### Phase 3：ExDoc 全プロジェクト横展開 ＆ GitHub Pages 自動公開
- [ ] 残り 5 つの Mix プロジェクトへ `:ex_doc` と `docs/0` 設定を横展開
  - `auth-server/mix.exs`
  - `assets-server/mix.exs`
  - `shared/alchemy_auth_client/mix.exs`
  - `shared/alchemy_client_ip/mix.exs`
  - `shared/alchemy_rate_limit/mix.exs`
- [ ] GitHub Pages 向けビルド＆公開ワークフロー（`.github/workflows/`）を作成
  - Elixir 6 プロジェクトの `mix docs` と Rust 各対象（`client/` ワークスペース、`protocol/`、`relay-agent/`、`wt-gateway/`）の `cargo doc --no-deps` をビルド
  - 静的ポータル `index.html` から `/elixir/{world,auth,assets,shared/...}/` および `/rust/{client,protocol,relay-agent,wt-gateway}/` へリンク
- [ ] CI でドキュメント品質ゲートを有効化（`mix docs --warnings-as-errors`、`cargo doc` の `broken_intra_doc_links` 検知など）
- [ ] 構造変更があったモジュールについて `.workspace/0_doc/architecture/current/` の該当地図との整合を確認

---

## 5. ExDoc 設定テンプレート（参考）

各 `mix.exs` に入れる `docs/0` の基本形（プロジェクトごとの責務・保証単位に合わせて `groups_for_modules` を調整する）。**注意**: `source_url_pattern` の `world-server/` は world-server 用の値なので、横展開時は各プロジェクトのディレクトリ名（`auth-server/`、`assets-server/`、`shared/alchemy_*/` 等）に差し替えること。`groups_for_modules` も実在するモジュール名（`WorldWeb` 等）に合わせて書き換えること。

```elixir
def project do
  [
    # ...
    docs: docs()
  ]
end

defp deps do
  [
    # ...
    {:ex_doc, "~> 0.34", only: :dev, runtime: false}
  ]
end

defp docs do
  [
    main: "readme",
    extras: ["README.md"],
    source_url: "https://github.com/FRICK-ELDY/alchemy",
    source_url_pattern: "https://github.com/FRICK-ELDY/alchemy/blob/main/world-server/%{path}#L%{line}",
    nest_modules_by_prefix: [World.Rooms, World.Moderation, World.Verifier],
    groups_for_modules: [
      Rooms: [~r/^World\.Rooms/],
      Verifier: [~r/^World\.Verifier/],
      Moderation: [~r/^World\.Moderation/],
      "Web / Controllers": [~r/^WorldWeb\.[A-Za-z]+Controller$/],
      "Web / Plugs": [~r/^WorldWeb\.Plugs/],
      "Mix tasks": [~r/^Mix\.Tasks\./]
    ]
  ]
end
```

---

## 6. 完了条件

- [ ] Phase 0〜3 の必須チェック項目が完了し、ローカルおよび GitHub Pages で Elixir（ExDoc）・Rust（rustdoc）の HTML ドキュメントが閲覧できる状態になっていること
- [ ] **本ファイル `.workspace/roadmap/memo/code-organization-and-docs-plan.md` を削除し、そのコミット／PR をもって本取り組みを完了とする**
