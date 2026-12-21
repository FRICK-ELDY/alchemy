# Alchemy — 総合評価レポート（第1評価者 Claude Opus 5.5 / 2026-12-22）

> 評価対象: `main` `5054ae31`（#937 マージ直後）
> 前回（自系統）: `460f83b`（2026-12-12）→ 今回まで **367 コミット**、PR #635〜#937
> 詳細: [weaknesses](opus-specific-weaknesses-2026-12-22.md) · [strengths](opus-specific-strengths-2026-12-22.md) · [proposals](opus-specific-proposals-2026-12-22.md)
> 回帰の起点: [まとめ 2026-12-12](../archive/2026-12-12/evaluation-2026-12-12.md) · [まとめ weaknesses](../archive/2026-12-12/specific-weaknesses-2026-12-12.md) · [自系統 2026-12-12](archive/2026-12-12/opus-evaluation-2026-12-12.md)
> 第2評価者（`gpt/`）の文書は参照していない。判定はすべて当日のコード再読とローカル実行に基づく。

## 総合点

| 項目 | 点 |
|:---|---:|
| プラス合計 | **+657** |
| マイナス合計 | **-10** |
| **正味** | **+647** |

> 前回（自系統）は +601 / -13 = +588。正味は **+59**。プラスの増分 +56 は、FlatBuffers FrameDelta の署名先行デコード、Formula カーネルの SoA / CSR 化と確保ゼロの計数テスト、既定剛体ソルバー AVBD、UIX（`world_ui`）、ブラウザ参加（web-guest・wt-gateway・WT ticket・allocate）、500 行の二層分割のリポジトリ全体化と CI ゲート、PR 衛生 CI による。継続項目は据え置き、前回の減点を塞いだだけの修正には加点していない。
> マイナスは、まとめの W1〜W13（-20）のうち 11 件が closed、2 件が partial。自系統の前回 8 件（-13）は 6 件 closed、2 件 partial（各 -1 据え置き）。新たに 7 件・-8 を見つけた。最大は **Formula / Dual-AST の Ring 1 書き込みが、人の編集に掛かる RBAC・保護ロック・サブツリー ACL・`ContextRadialRoot` 本人限定を通らない**（-2）。

---

## 観点別スコア

| ブロック | 観点 | + | - | 正味 | 前回正味 |
|:---|:---|---:|---:|---:|---:|
| 運営側コア | auth-server | +33 | 0 | **+33** | +33 |
| 運営側コア | assets-server | +45 | 0 | **+45** | +45 |
| 運営側コア | world-server | +93 | 0 | **+93** | +88 |
| 共通契約 | protocol/ | +64 | 0 | **+64** | +58 |
| 共通契約 | client/shared-sim・client-core | +38 | 0 | **+38** | +29 |
| ホスト端末 | client/host-server | +78 | -2 | **+76** | +72 |
| ホスト端末 | client/app（web-guest・音声クレート・HostSupervisor 含む） | +116 | 0 | **+116** | +102 |
| ホスト端末 | launcher/ | — | — | **対象外（退役）** | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent / wt-gateway | +33 | -1 | **+32** | +27 |
| 横断 | テスト戦略 | +54 | -2 | **+52** | +48 |
| 横断 | 可観測性 | +13 | 0 | **+13** | +13 |
| 横断 | エラーハンドリング | +9 | 0 | **+9** | +9 |
| 横断 | 変更容易性・保守性 | +17 | -3 | **+14** | +12 |
| 横断 | 開発者体験（DX） | +13 | 0 | **+13** | +10 |
| 横断 | セキュリティ・配布可能性 | +20 | 0 | **+20** | +18 |
| 横断 | プロジェクト全体設計 | +31 | -2 | **+29** | +24 |
| | **合計** | **+657** | **-10** | **+647** | **+588** |

Optional Profile（billing / market-server）はディレクトリ未設置のため評価対象外。新設の `wt-gateway/`（① Apache-2.0）は転送・エッジ、`client/web-guest/`（② MPL-2.0）は client/app の観点で評価した。Proprietary（pgvector 検疫・波及検証の閾値）は OSS ツリーに求めていない。`DefaultRippleEngine` は「owner 以外の canonical despawn 拒否」という権限規則だけで、閾値ヒューリスティックを持たないため、ライセンス境界の違反ではない。
Common Tools は、評価対象 `5054ae31` の時点ではスライス計画（#937・s-933〜s-936）だけで、コア実装（#938）は対象コミットの後にマージされたため採点していない。

---

## 一言でいうと

前回の弱点は、まとめの 13 件のうち 11 件がコード上で閉じた。`PROTOCOL_PIN` は互換テストと専用 CI ジョブつきで上がり、`architecture/` は 119 コミットで更新され、PR 本文の欄まで CI が検査する。Save の破壊防止は件数しきい値をやめて `verify_ripple/3` 経由の権限規則になり、snapshot はキャッシュとトークンバケットを持ち、handover は期待ハッシュが無ければ起動を止める。本番コードの 500 行超は 0 件になった。改善計画が数日で文面どおりに入る流れは、3 回続けて確認できた。

この 10 日でいちばん伸びたのは **ホットパスのデータ指向化と、ブラウザ参加の経路**。60Hz の FrameDelta は FlatBuffers になり、署名 → ドメインタグ → 上限つき Verifier の順に門番してからゼロコピーで読む。Formula カーネルは式を SoA の命令列に、impulse を CSR にコンパイルし、定常 tick の確保回数 0 を計数アロケータで assert する。ブラウザからは web-guest（wasm）が `session_sk` を RAM に閉じたまま wt-gateway に PoP だけを渡し、world の ticket・relay-agent の allocate・Gateway が protocol の同じ検証関数を使う。Resonite / VRChat に無いブラウザ参加を、Untrusted な中継を前提に組んでいる。

穴は **新しい書き込み経路が既存の保証を迂回すること** に出た。Formula の Ring 1 効果は、人の編集に掛かる co-editor RBAC・保護ロック・サブツリー区画・s-888 の「Context Radial は本人のみ」を通らずに台帳へ書かれる（非保証として文書化はされているが、co-editor を本番で配った瞬間に顕在化する）。ほかに、WAN ACL が `…/edit_log` を許さず増分 catchup が WAN で届かないこと、テストコードが clippy で検査されていないこと、ローカル CI の world が 3 件落ちること、保証表が経緯の羅列になってきたこと、新旧の系統（`system_ui` と UIX、XPBD と AVBD と Rapier）を引退条件なしに並走させていることを指摘した。10 日で client が 91k → 127k 行、shared-sim が 21k → 45k 行に増える速度に対して、否定系テストとレビューの観点が追いついていない。

---

## 前回からの変化（回帰判定 A）

### まとめ 2026-12-12（W1〜W13・-20）

| 判定 | 項目 |
|:---|:---|
| **closed（11）** | W1 `PROTOCOL_PIN` 未更新・W2 `architecture/` 未更新・W3 Save 件数しきい値・W4 snapshot 全量構築・W5 肥大の移転・W6 `decimal` / `hpax` アドバイザリ・W7 交代時の `op_chain_hash` 照合・W8 Windows の並行テスト失敗・W11 Hierarchy フィルタ / EntityId 採番・W12 通報証拠の PUT 前墓標・W13 オーバーレイ再取得の打切り追跡 |
| **partial（2）** | W9 Sheet → Arena と SimPatch の並走（順序表は入ったが並走は残る・-1 据え置き）・W10 `allow(dead_code)`（120 → 109 件、分類は一部のみ・-1 据え置き） |
| **open（0）** | — |
| **superseded（0）** | — |

### 自系統 2026-12-12（8 件・-13）

| # | 前回の指摘（点） | 判定 |
|:---:|:---|:---:|
| 1 | S25 の破壊的 Save 拒否（world -2） | **closed** |
| 2 | snapshot queryable の全量構築（host -2） | **closed** |
| 3 | 交代時の `op_chain_hash` 照合（host -1） | **closed** |
| 4 | 肥大の移転（app -2） | **closed** |
| 5 | `operator_prefs` の並行テスト（テスト -1） | **closed** |
| 6 | Sheet → Arena と SimPatch の並走（保守性 -1） | **partial** |
| 7 | `allow(dead_code)` の倍増（保守性 -1） | **partial** |
| 8 | `architecture/` 未更新（全体設計 -3） | **closed** |

行番号つきの根拠は [weaknesses](opus-specific-weaknesses-2026-12-22.md) 末尾の「前回指摘の再判定」節に記載。前回改善計画の P0・P1 の 6 項目はすべて文面どおりに入り、P2 は 4 項目中 2 項目が完全、2 項目（W9・W10）が部分的に入った。基準回帰（ルール B）は、`evaluation.mdc` に変更が無いため該当なし。

### 当日の新規マイナス

1. **Formula / Dual-AST の Ring 1 書き込みが、編集レーンの RBAC・保護ロック・サブツリー ACL・`ContextRadialRoot` 本人限定の外を通る** `-2`（host-server）
2. **WAN の zenohd ACL に `…/edit_log` が無く、S16 の増分 catchup が WAN で届かない（正本が穴を自ら書いたまま）** `-1`（relay）
3. **client の clippy ゲートが `--all-targets` を持たず、テストコードに 45 件のエラーが溜まっている** `-1`（テスト）
4. **ローカル CI（`ci.sh world`）が `main` で 3 件失敗。x0167 のテストがリポジトリ相対パスに依存し、P1-3 の教訓が再適用されていない** `-1`（テスト）
5. **新旧の系統（`system_ui` / UIX / `ui-core`、XPBD / AVBD / Rapier）を引退条件なしに並走させる傾向** `-1`（保守性）
6. **保証表がスライス ID つきの変更履歴になり、`client.md` の 30Hz / protobuf 記述など古い記述も残る。`wt-gateway` の保証表が無い** `-1`（全体設計）
7. **`Auto update PR branches` が secret 未設定のまま `main` の push ごとに失敗（60 回以上）** `-1`（全体設計）

（このほか、partial の据え置きとして保守性 -1 × 2。新規 7 件・-8 と据え置き 2 件・-2 で、当日マイナスは -10。）

---

## ローカル CI の結果（2026-12-22・Windows 11 + Docker Desktop 29.8.2）

| 対象 | 結果 | 備考 |
|:---|:---|:---|
| client `cargo fmt --check` | PASS | |
| client `cargo clippy --workspace -- -D warnings`（CI と同じ形） | PASS | rustc 1.99.1。`CARGO_TARGET_DIR=client/target` |
| client `cargo clippy --workspace --all-targets -- -D warnings` | **FAIL（参考）** | CI はこの形を走らせていない。client テストバイナリ 43 件・host-server テスト 2 件。新規マイナス 3 |
| client `cargo deny check advisories` | PASS | cargo-deny 0.20.2 |
| client `cargo test --workspace --no-fail-fast` | **PASS** | **2,482 passed / 0 failed / 2 ignored**（前回 約 2,076 件・6 件失敗）。app 1,157・host-server 106 + 331・shared-sim 376 + formula 27・audio-io 108 + 12・voice-bus 86 + 2・audio-core 74 + 4・voice-clip 1 + 4 + 34・ui-core 30・client-core 29・web-guest 27 + 5・trust 22・ui-text 21・zenoh-connect 17・vcs-store 7・e2e-probe 2 |
| protocol `cargo test` | PASS | 約 252 passed / 1 ignored（前回 188） |
| relay-agent `cargo test` | PASS | 55 tests（前回 46） |
| wt-gateway `cargo test --features vector-harness` | PASS | 約 59 tests / 1 ignored |
| auth（Docker: deps.get / hex.audit / format / compile -Werror / credo --strict / ecto / test） | PASS | **205 tests, 0 failures**（前回 200）。`hex.audit` も緑 |
| world（Docker: 同上） | **FAIL** | **485 tests, 3 failures**（前回 450）。`hex.audit` は緑。3 件とも `WebGuestStaticTest` が `client/web-guest/static/public` を読めない（Docker に未マウント）。GitHub Actions の World CI はリポジトリ全体をチェックアウトするため緑。新規マイナス 4 |
| assets（Docker: 同上） | PASS | **261 tests, 0 failures**。`hex.audit` も緑 |

GitHub Actions（`gh run list --branch main`）:

- Rust CI・E2E Compose・Docs・Protocol CI・World Server CI・Assets Server CI・WT 系 compose 3 本・Host cargo-fuzz は、対象コミット前後の `main` でいずれも success。
- **`Auto update PR branches` だけが 12-19 以降すべて failure**（`UPDATE_BRANCH_TOKEN` 未設定で fail-closed）。新規マイナス 7。
- 前回指摘した「パスフィルタで World CI の赤が放置される」は、`ci-gate` 集約と `daily-deps-audit.yml`（当日 success）で構造的に解消した。

実行しなかったもの（環境制約）:

- `make ci-e2e`・WAN / 音声 E2E・WT compose E2E・fuzz：Linux ランナー前提の長時間ジョブのため、GitHub Actions の当日結果で代替した。
- XR 実機・ブラウザ実機での Web Guest 参加・GPU 描画結果の目視。UIX・Dev Tool・ConeMesh はコードとテストで評価した。

---

## git の状態

- HEAD: `5054ae31`（#937 docs(roadmap): Common Tools 基盤と Dev Tool 装備のスライス計画）。評価中に `origin/main` へ #938（s-933 Common Tools コア）がマージされたが、対象外。
- 前回 `460f83b` から 367 コミット、PR #635〜#937。1,822 ファイル、+283,982 / -149,312 行。主な流れ:
  - #635〜#646：前回改善計画 P0〜P2（PIN 互換、`architecture/` 同期、Save の `verify_ripple` 化、snapshot キャッシュ、handover fail-closed、prefs の注入化、`allow(dead_code)` 分類、Sheet / SimPatch 順序表）
  - x0155〜x0169：Web Guest / WebTransport（WT ticket、wt-gateway、relay-agent allocate、web-guest wasm、revoke・lease 更新、Phoenix 公開エッジ、compose E2E）
  - s-787〜s-815：AVBD 剛体ソルバー、RigidBody と Collider / Grabbable の分離、連合アセット URI
  - s-830〜s-847：500 行ルールの二層分割（リポジトリ全体）と CI ゲート
  - s-866〜s-888：UIX Wave 1〜5、共有 Canvas と Grab の両立、Context Radial の UIX 化と本人限定 ACL
  - s-897〜s-899：FlatBuffers FrameDelta（`PROTOCOL_PIN` 0.30.0-s899）、snapshot との分離、AEAD バッファ再利用
  - s-909〜s-914：Formula カーネル（SoA IR・CSR impulse・DSL・AST 差分・ノードエディタ）
  - s-701 / s-720 / s-926：Dev Tool（Desktop）、New Entity の Dev Tool 移管、ConeMesh / ConeCollider
  - 運用：`ci-gate` 集約と ruleset、PR 衛生 CI、`review-lessons.mdc`、日次依存監査、worktree / スライス投入スクリプト
- 新規依存（`flatbuffers`、`rapier3d`（optional）、wt-gateway の `wtransport` ほか）は、いずれも `Cargo.toml` に人の承認日が記録されている。
- 期間の速度: 10 日で 367 コミット、1 PR 3,000〜4,000 行の規模が続く。PR 運用と CI は守られているが、新機能が既存の保証を迂回しないかという「否定系」の確認が速度に追いついていない（Formula の権限迂回がその例）。速度そのものは減点していない。
- 作業ツリー: 前回評価文書のアーカイブ移動が未コミット（本評価の前から。第 2 評価者の文書は開いていない）。本評価では評価文書 4 本以外を変更していない（実行ログは `client/target/eval-*.log`）。

---

## 観点別の所見

### auth-server

#### ✅ プラス点
- 継続 +33。期間中は依存パッチと Web Guest 向け CORS。

#### ❌ マイナス点
- なし。

#### 💡 提案
- 年齢区分の refresh 時再評価、アドバイザリ対応手順の定型化（継続）。

**小計: +33 / -0 = +33点**

### assets-server

#### ✅ プラス点
- 継続 +45。

#### ❌ マイナス点
- なし。

#### 💡 提案
- 読み取り系の緩い rate limit（継続）。

**小計: +45 / -0 = +45点**

### world-server

#### ✅ プラス点
- 継続 +90。WT ticket・Gateway revoke・公開エッジを Room Token と同じ鍵と共有ベクタで組んだ（+2）、`alch://` 連合アセット URI の共有ベクタ検証と Save の出所検疫（+1）。

#### ❌ マイナス点
- なし（前回 -2 は closed）。

#### 💡 提案
- `ALCHEMY_EXPECTED_OP_CHAIN_HASH` を world から注入、co-editor 付与の正本化、GatewayNotify の durable outbox。

**小計: +93 / -0 = +93点**

### protocol/

#### ✅ プラス点
- 継続 +58。FlatBuffers FrameDelta の署名先行・上限つき Verifier・コンパイル時サイズ固定・生成コード差分ゲート（+4）、WT 経路の契約を 4 者で共有（+2）。

#### ❌ マイナス点
- なし（前回まとめ W1 は closed）。

#### 💡 提案
- Formula DSL の fuzz を `protocol/fuzz/` と同じ枠で。

**小計: +64 / -0 = +64点**

### client/shared-sim・client-core

#### ✅ プラス点
- 継続 +29。Formula カーネルの SoA / CSR と確保ゼロの証明（+3）、DSL と AST 差分（+2）、AVBD 既定ソルバー（+3）、コンポーネント登録表と役割の SSoT（+1）。

#### ❌ マイナス点
- なし（Formula の権限迂回は適用側の host-server で計上）。

#### 💡 提案
- Formula の Ring 1 を作者の権限で評価、AVBD の円錐対応、Logic 予算超過の可視化。

**小計: +38 / -0 = +38点**

### client/host-server

#### ✅ プラス点
- 継続 +75。FrameDelta publish のバッファ再利用（+1）、`ContextRadialRoot` 本人限定 ACL（+2）。

#### ❌ マイナス点
- Formula / Dual-AST の Ring 1 書き込みが編集レーンの権限検査を通らない（-2）。

#### 💡 提案
- snapshot キャッシュに封緘済みバイトを持つ。

**小計: +78 / -2 = +76点**

### client/app

#### ✅ プラス点
- 継続 +104。UIX（+3）、web-guest（+3）、Spatial Lens の参照つかみと共有 Inspector（+2）、Formula ノードエディタ（+2）、Dev Tool と ConeMesh（+1）、ObjectRoot Grab と Canvas 操作の両立（+1）。

#### ❌ マイナス点
- なし（前回 -2 は closed。並走の指摘は保守性で計上）。

#### 💡 提案
- `system_ui` → UIX の Phase B に期日、Dev Tool の XR 対応。

**小計: +116 / -0 = +116点**

### relay-server / relay-agent / wt-gateway / edge

#### ✅ プラス点
- 継続 +27。wt-gateway の新設（+4）、relay-agent の WT allocate（+2）。

#### ❌ マイナス点
- WAN ACL に `…/edit_log` が無い（-1）。

#### 💡 提案
- `architecture/wt-gateway.md` の新設、内部 HTTP の手書きパーサの扱いを明記または置換（依存追加は人に回す）。

**小計: +33 / -1 = +32点**

### テスト戦略

#### ✅ プラス点
- 継続 +49。テスト 2,482 件と Windows 全緑（+2）、WT compose E2E 3 本（+2）、確保ゼロの計数テスト（+1）。

#### ❌ マイナス点
- テストコードが clippy で検査されていない（-1）。
- ローカル CI の world が 3 件失敗（-1）。

#### 💡 提案
- `--all-targets` 化、world コンテナへの静的ファイルのマウント、5,000 行級テストファイルの分割。

**小計: +54 / -2 = +52点**

### 可観測性

#### ✅ プラス点
- 継続 +13。

#### ❌ マイナス点
- なし（前回まとめ W13 は closed）。

#### 💡 提案
- snapshot キャッシュのヒット率、Logic 予算の間引き回数、WT セッション数をメトリクスにする。

**小計: +13 / -0 = +13点**

### エラーハンドリング

#### ✅ プラス点
- 継続 +9。

#### ❌ マイナス点
- なし。

#### 💡 提案
- なし。

**小計: +9 / -0 = +9点**

### 変更容易性・保守性

#### ✅ プラス点
- 継続 +14。500 行の二層分割のリポジトリ全体化と CI ゲート（+3）。

#### ❌ マイナス点
- Sheet → Arena と SimPatch の並走（-1・partial 据え置き）。
- `allow(dead_code)` の分類が一部のみ（-1・partial 据え置き）。
- 新旧系統を引退条件なしに並走させる傾向（-1）。

#### 💡 提案
- 並走を始めるスライスに `retires:` を必須にする、`allow(dead_code)` の件数と分類を PR ログに出す。

**小計: +17 / -3 = +14点**

### 開発者体験（DX）

#### ✅ プラス点
- 継続 +10。worktree / スライス投入スクリプトと Issue フォーム（+1）、Docs ワークフロー（+2）。

#### ❌ マイナス点
- なし。

#### 💡 提案
- ステップ時間と失敗理由の記録（継続）。

**小計: +13 / -0 = +13点**

### セキュリティ・配布可能性

#### ✅ プラス点
- 継続 +18。日次依存監査（+1）、新規依存への人の承認日の記録（+1）。

#### ❌ マイナス点
- なし（前回まとめ W6 は closed）。

#### 💡 提案
- GatewayNotify のトークン流用経路を prod で拒否する。

**小計: +20 / -0 = +20点**

### プロジェクト全体設計

#### ✅ プラス点
- 継続 +27。PR 衛生 CI（+2）、`ci-gate` と ruleset（+1）、`review-lessons.mdc`（+1）。

#### ❌ マイナス点
- 保証表の変更履歴化と古い記述（-1）。
- `Auto update PR branches` の常時失敗（-1）。

#### 💡 提案
- 保証表のセルを現行の性質だけにする、新しい書き込み経路には否定系テストを必須にするレビュー観点。

**小計: +31 / -2 = +29点**

---

## 同種 OSS との比較

| 軸 | 比較対象 | 所見 |
|:---|:---|:---|
| フレーム直列化 | Bevy（replicon / lightyear）/ Godot MultiplayerSynchronizer / Zenoh | 他は信頼できるピアを前提に直接デコードする。FrameDelta は署名 → ドメインタグ → 上限つき Verifier → ゼロコピーの順で、Untrusted Host の出力を門番する。生成コードの差分を CI で固定する点も含め、プロダクション水準 |
| 論理実行器 | Resonite ProtoFlux / VRChat Udon / Roblox Luau | 実行効率（SoA 命令列・CSR・確保ゼロの証明）は ProtoFlux より明確に整理されている。一方、ProtoFlux は「Slot の所有者権限で動く」前提があり、Formula は書き込み先の権限を見ない。権限モデルではまだ ProtoFlux に劣る |
| 剛体物理 | Rapier / PhysX / Jolt | AVBD は OBB / 球 / 地面に限られ、連続衝突や凸包は持たない（非保証に明記）。Rapier を比較用 feature に置き、既定経路の依存を増やさない判断は堅実。広域判定が既存 LBVH と別の SAP なのは整理の余地 |
| UI | Resonite UIX / Unity UI Toolkit / Godot Control | UIX は SoA・dirty 追跡・ローカル揮発プレビューで、帯域と台帳への書き込みまで考えている点は Resonite より一段整理されている。旧 `system_ui` との二重構造は Godot 3 → 4 の移行期に近い |
| ブラウザ参加 | VRChat / Resonite（なし）/ Hubs（WebRTC） | Hubs は SFU を信頼する。web-guest + wt-gateway は鍵を中継に渡さず、PoP と ticket の束縛で中継を Untrusted に置く。この分野では先行例が少ない |
| 規約の機械化 | Bevy（CI lint・RFC）/ Phoenix（format / credo） | PR 本文と実差分の一致、500 行、ライセンス階層、frontmatter まで CI で検査するのは Bevy より細かい。ただしテストコードの clippy は Bevy（`--all-targets`）に劣る |
| ドキュメント | Bevy（リリースノート）/ Godot（クラスリファレンス） | 保証 / 非保証のモジュール文書は両者より厳格。正本の保証表は更新されるようになったが、セルが経緯で膨らみ、Godot のクラスリファレンスのような「現行の性質だけを引ける」形から遠ざかっている |

---

## 次の一手（第1評価者の推奨順）

1. **Formula の Ring 1 効果を、最後に Formula を書いたアクターの権限で評価する。** 人の編集と同じ ACL 関数（RBAC・保護ロック・サブツリー区画・`ContextRadialRoot`）を `apply_logic_ring1_effect` で通し、否定系テストを足す。co-editor の本番付与より先に行う。
2. **WAN ACL に `…/edit_log` を足し、WAN E2E で増分 catchup を固定する。** `trust-boundary.md` L95 の非保証を消せる。
3. **client の clippy を `--all-targets` にし、world のローカル CI に静的ファイルをマウントする。** どちらも「ローカルで緑なら GitHub でも緑、逆も同じ」を取り戻す作業。
4. **`Auto update PR branches` のトークンを登録する（人の作業）か、未設定時に skip へ落とす。** `main` の赤を本物の失敗だけにする。
5. **保証表のセルを現行の保証 / 非保証だけにし、`client.md` を s-899 に合わせ、`architecture/wt-gateway.md` を新設する。**
6. **並走を始めるスライスに旧系統の引退条件を必須にし、`system_ui` → UIX の Phase B と W9（Sheet / SimPatch）の引退に期日を置く。** `allow(dead_code)` の件数と分類も同じ PR 衛生 CI に載せる。
7. world / HostSupervisor から `ALCHEMY_EXPECTED_OP_CHAIN_HASH` を注入し、handover の検疫昇格を端から端までつなぐ。

---

## 評価の前提

- 旧 Elixir 権威実行前提は使っていない。Formula / Dual-AST は Pure Rust の論理実行器、AVBD は shared-sim の既定ソルバーとして評価した。
- 目標のみの機能（Dev Tool の XR 対応、AVBD の円錐、Common Tools の後続スライス、音声 P2P・AEC・verifier の実エンジン・billing / market 等）は減点せず、提案または対象外とした。
- 非保証欄に明記されていても、**既定経路で走り、既存の保証と矛盾する性質**（Formula の権限迂回、WAN で catchup が届かない ACL）は減点対象にした。ただし現時点で悪用経路が限られる点（co-editor 未配布）は点数に反映した。
- 前回の減点を塞いだだけの修正（P0〜P2）には加点していない。500 行分割と PR 衛生 CI は、W5 / W2 の解消を超えてリポジトリ全体と別の検査項目に広げた部分だけを加点した。
- 出荷速度そのもの（10 日 367 コミット、AI による実装とレビュー）は減点していない。速度が原因と見られる具体的な欠陥（Formula の権限迂回、x0167 のテストのパス依存）だけを個別に計上した。
