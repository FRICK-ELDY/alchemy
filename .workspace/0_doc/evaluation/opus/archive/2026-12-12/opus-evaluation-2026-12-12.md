# Alchemy — 総合評価レポート（第1評価者 Claude Opus 5.5 / 2026-12-12）

> 評価対象: `main` `460f83b`（#634 マージ直後）
> 前回（自系統）: `85d06e2`（2026-12-07）→ 今回まで **243 コミット**、PR #590〜#634（R0〜R1 描画、S1〜S28 共同創作基盤、x0154 Phase 2a〜2c 音声 E2E、前回指摘への P1 / P2 対応）
> 詳細: [weaknesses](opus-specific-weaknesses-2026-12-12.md) · [strengths](opus-specific-strengths-2026-12-12.md) · [proposals](opus-specific-proposals-2026-12-12.md)
> 回帰の起点: [自系統 2026-12-07 weaknesses](archive/2026-12-07/opus-specific-weaknesses-2026-12-07.md) · [まとめ 2026-12-07 weaknesses](../archive/2026-12-07/specific-weaknesses-2026-12-07.md)
> 第2評価者（`gpt/`）の文書は参照していない。判定はすべて当日コードの再読と実行に基づく。

## 総合点

| 項目 | 点 |
|:---|---:|
| プラス合計 | **+601** |
| マイナス合計 | **-13** |
| **正味** | **+588** |

> 前回は +553 / -7 = +546。正味は **+42**。プラスの増分 +48 は、Dual-AST Kernel（前回の目標項目）、32 バイト CAS 前提つきの共同 Undo / Redo、co-editor RBAC・保護ロック・サブツリー ACL、PBS / Toon / ACES と動的 uniform プール、編集ワイヤの 12 op 化と `op_chain_hash` 連鎖、PlannedHandoverBundle、Save の出所検査、client-core の wasm32 ゲート、音声 E2E の拡張による。継続項目は据え置き、前回の減点を塞いだだけの修正には加点していない。
> マイナスは、自系統の前回 6 件（-7）のうち 3 件が closed、1 件が closed のうえ新規項目に後継、1 件が superseded、1 件が open。新たに 6 件・-10 を見つけた（superseded の再採点 -2 を含めると、当日マイナスは 8 件・-13）。最大は **S1〜S28 の 40 本超の PR が `architecture/` の保証表・信頼境界表を 1 行も更新していない**（-3）。

---

## 観点別スコア

| ブロック | 観点 | + | - | 正味 | 前回正味 |
|:---|:---|---:|---:|---:|---:|
| 運営側コア | auth-server | +33 | 0 | **+33** | +33 |
| 運営側コア | assets-server | +45 | 0 | **+45** | +43 |
| 運営側コア | world-server | +90 | -2 | **+88** | +86 |
| 共通契約 | protocol/ | +58 | 0 | **+58** | +53 |
| 共通契約 | client/shared-sim・client-core | +29 | 0 | **+29** | +21 |
| ホスト端末 | client/host-server | +75 | -3 | **+72** | +67 |
| ホスト端末 | client/app（音声クレート・HostSupervisor 含む） | +104 | -2 | **+102** | +86 |
| ホスト端末 | launcher/ | — | — | **対象外（退役）** | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent | +27 | 0 | **+27** | +27 |
| 横断 | テスト戦略 | +49 | -1 | **+48** | +42 |
| 横断 | 可観測性 | +13 | 0 | **+13** | +13 |
| 横断 | エラーハンドリング | +9 | 0 | **+9** | +9 |
| 横断 | 変更容易性・保守性 | +14 | -2 | **+12** | +13 |
| 横断 | 開発者体験（DX） | +10 | 0 | **+10** | +9 |
| 横断 | セキュリティ・配布可能性 | +18 | 0 | **+18** | +18 |
| 横断 | プロジェクト全体設計 | +27 | -3 | **+24** | +26 |
| | **合計** | **+601** | **-13** | **+588** | **+546** |

Optional Profile（billing / market-server）はディレクトリ未設置のため評価対象外。`launcher/` は退役済みで、責務は `client/app/src/host_supervisor.rs` で評価した。Proprietary（pgvector 検疫・波及検証の閾値ヒューリスティック）は OSS ツリーに求めていない。新 crate `client/client-core` は Pure Rust 共有核として shared-sim と同じ観点で評価した。

---

## 一言でいうと

前回の弱点は、まとめの 12 件のうち 9 件がコード上で閉じた。Custom 接続は許可リスト方式で TLS 既定になり、通報クリップの削除は tombstone と CAS で再試行が保証され、OpenSSL の版は起動時に検査され、CAS の読取障害は 503 + `Retry-After` に分かれた。改善計画が文面どおりに実装される流れは今回も続いている。

この 5 日間でいちばん伸びたのは **共同創作の基盤**。Dual-AST Kernel は tick 予算と Ring 1（永続）/ Ring 2（揮発）の出力を型で分け、「600 tick 回しても永続側に 1 件も書かない」をテストで固定した。共同 Undo は「いまの値が自分の書いた値と一致するときだけ戻す」を 32 バイトのハッシュで判定し、他人の上書きを巻き戻さない。権限は co-editor・保護ロック・サブツリー区画を 1 回の台帳ロックで全 op に掛ける。描画は Cook-Torrance GGX と Toon を入れ、16 体の描画上限を wgpu の定石どおりの動的 uniform プールで外した。Resonite のエディタ体験に近いものを、ホストを信用しない前提のまま組み上げている。

穴は **速度に文書と構造が追いつかないこと** に出た。S1〜S28 は 2 日で 40 本超の PR として入ったが、信頼境界表と保証表は 1 行も更新されず、`client.md` は撤去済みの「描画 16 体上限」や実装済みの「Dual-AST Kernel」を非保証のまま載せている。前回 P2-9 で自ら定めた「スライス完了条件に現行地図の更新」を、定めた直後に守れていない。コードでは、snapshot 応答が問い合わせごとに SceneStore 全量を物理と同じロック下で組み立てること、S25 の「破壊的 Save 拒否」が件数しきい値で回避も誤拒否も容易なこと、host 交代の連鎖ハッシュ照合が本番で `None` なことを指摘した。`system_ui/mod.rs` の分割は済んだが、肥大は surface と extract へ移った。

---

## 前回からの変化（回帰判定 A）

### 自系統 2026-12-07 のマイナス（6 件・-7）

| # | 前回の指摘（点） | 判定 | 当日の扱い |
|:---:|:---|:---:|:---|
| 1 | Custom 接続の平文既定（-2） | **closed** | `operator_prefs.rs` の `expand_custom` が TLS 既定、平文は `host_is_loopback_or_lan` の許可リストのみ。否定系テスト多数 |
| 2 | `system_ui/mod.rs` の膨張（-1） | **superseded** | 当該ファイルは 6,645 → 337 行。肥大は別ファイルへ移り、client/app -2 として再採点 |
| 3 | world 音声ベクタテストのパス依存（-1） | **closed** | compose で `protocol/testdata` を読み取り専用マウント。world 450 tests, 0 failures |
| 4 | 前提ツールの記載（-1） | **closed** | README・`wsl-setup.sh` 更新、`openssl_version.rs` で起動時に版を検査 |
| 5 | `current/` に音声帯が無い（-1） | **closed → 後継** | 音声帯は反映済み。ただし S1〜S28 で同じ規則が破られ、全体設計 -3 を新規計上 |
| 6 | 状態表現の並走（-1） | **open（-1 据え置き）** | Sheet → Arena の写しは残り、S26 で SimPatch 経路が追加。`live_edit.rs` の文書も古い |

### まとめ 2026-12-07（W1〜W12・-15）

| 判定 | 項目 |
|:---|:---|
| **closed（9）** | W1 Custom 平文・W2 通報クリップ削除・W3 OpenSSL 実行時互換・W4 ash アドバイザリ・W5 world fixture・W8 現行地図の音声帯・W10 CAS 読取障害・W11 オーバーレイ収束・W12 前提ツール |
| **open（1）** | W7 状態表現の並走 |
| **superseded（2）** | W6 UI 状態の集中（client/app -2 へ）・W9 保証表の非保証ずれ（partial を経て全体設計 -3 へ） |

詳細な根拠は [weaknesses](opus-specific-weaknesses-2026-12-12.md) 末尾の「前回指摘の再判定」節に記載。前回改善計画の手順（許可リスト・tombstone + CAS・起動時検査・503 分離）は、ほぼ文面どおりに実装されている。

### 当日の新規マイナス

1. **S1〜S28 が `architecture/` の保証表・信頼境界表・現行地図を更新していない** `-3`（全体設計）
2. **S25 の破壊的 Save 拒否が件数しきい値で、回避も誤拒否も容易。`verify_ripple/3` を通らず保証表にも無い** `-2`（world）
3. **snapshot queryable が問い合わせごとに SceneStore 全量をロック下で構築し、キャッシュもレート制限も無い** `-2`（host-server）
4. **host 交代・CrashPromote の `op_chain_hash` 照合が本番で `None`、候補選択は未配線、Planned でバンドルが解けないと黙って復元を省く** `-1`（host-server）
5. **`operator_prefs` の epoch テストがプロセス全域の状態を共有し、Windows の全件実行で 6 件失敗** `-1`（テスト）
6. **`allow(dead_code)` が 60 → 120 件、古いスライスを指す理由とモジュール文書のずれ** `-1`（保守性）

（このほか、superseded の再採点として client/app -2、open の据え置きとして保守性 -1。）

---

## ローカル CI の結果（2026-12-12・Windows 11 + Docker Desktop）

| 対象 | 結果 | 備考 |
|:---|:---|:---|
| client `cargo fmt --check` / `clippy -D warnings` / `cargo deny`（advisories） / `build` | PASS | `CARGO_TARGET_DIR=client/target` を指定（サンドボックスの一時ディレクトリでは `opusic-sys` の cmake が失敗するため。前回と同じ環境上の注意） |
| client `cargo test --workspace --no-fail-fast` | **FAIL（6 件）** | **コード起因**。約 2,076 tests のうち app 989 passed / 6 failed。`operator_prefs::tests::clear_without_remember_me_does_not_bump_epoch` が `left: 2, right: 1` で落ち、同じテストロックを使う 5 件が `PoisonError` で連鎖。全件実行で 2 回中 2 回再現、単独では PASS。GitHub Actions（Ubuntu）では緑。内訳: app 995・host-server 105 + 268・shared-sim 277（+2 ignored）・audio-io 120・voice-bus 88・audio-core 78・voice-clip 39・ui-core 30・ui-text 21・trust 21・zenoh-connect 17・vcs-store 7・client-core 7・e2e-probe 1 |
| relay-agent fmt / clippy / build / test | PASS | 46 tests。Git 同梱 OpenSSL 3.5.9 で版ゲートを通過 |
| protocol `cargo test` / protoc スキーマコンパイル | PASS | 188 tests（lib 169 + 統合 19） |
| auth（Docker: deps.get / **hex.audit** / format / compile -Werror / credo --strict / ecto / test） | **FAIL** | **依存起因**。`hex.audit` が `decimal 3.2.0`（EEF-CVE-2026-137152・MEDIUM）と `hpax 1.1.0`（EEF-CVE-2026-129527 / -139970 / -144493・MEDIUM）で exit 1。**診断実行**（hex.audit を記録したうえで残りを実行）: format / compile / credo PASS、**200 tests, 0 failures** |
| world（Docker: 同上） | **FAIL** | 依存起因（同上）。診断実行: format / compile / credo PASS、**450 tests, 0 failures**（前回落ちた音声ベクタ 3 件も通過） |
| assets（Docker・`mix clean --deps` 込み） | **FAIL** | 依存起因（同上）。診断実行: format / compile / credo PASS、**261 tests, 0 failures** |
| shared/alchemy_*（Docker） | PASS | auth_client 18 / client_ip 9 / rate_limit 7 |
| prod compose config | PASS | |
| **RESULT（`ci.sh all`）** | **FAILED** | 内訳: コード起因 1（`operator_prefs` の並行テスト）、依存起因 1（`decimal` / `hpax` アドバイザリ・3 サービス共通） |

GitHub Actions（`gh run list --branch main`）:

- **Rust CI** と **E2E Compose** は #633（2026-12-11T23:48Z）で success。
- **World Server CI は #630 マージ後（2026-12-11T21:31Z）から `main` で failure**（`hex.audit`）。#630 の PR チェックは全通過しており、アドバイザリはマージ後に公開されたと見られる。以降の PR はパスフィルタで World CI を起動していないため、赤が放置されている。依存更新は guardrails 上「人に回す」対象なので減点はせず、提案に「日次の監査ジョブ」を記録した。

実行しなかったもの（環境制約）:

- `make ci-e2e` と WAN / 音声 E2E、`voice-load-e2e`：Linux ランナー前提の長時間ジョブのため未実行。GitHub Actions の当日結果で代替した。
- `make ci-fuzz`：GitHub Actions 側のジョブ。定義のみ確認。
- XR 実機・音声実デバイス・GPU 描画結果の目視。PBS / Toon は WGSL と uniform 契約・CPU 側テストで評価した。

---

## git の状態

- HEAD: `460f83b`（#634 docs: Elixir OTP とアクターモデルのメモ）
- 前回 `85d06e2` から 243 コミット、PR 45 本（#590〜#634）。すべて PR 経由でマージ（first-parent 履歴で確認）。主な流れ:
  - #590〜#599：R0〜R1 描画（頂点属性・リニア + トーンマップ・Inspector の Property Schema・FrameLights GPU 契約・PBS・Toon / アウトライン・ライト / マテリアル同期・Inspector ライティング結線）
  - #600〜#619：S1〜S16（SceneStore 第一級コンポーネント・クライアントミラー・Inspector 純 Lens・コンポーネント wire / Save・Late Join RoomSnapshot・Undo / Redo + RBAC + 保護ロック・XR Lens・Duplicate / Prefab・CRUD / 構造 Undo / バッチ・Gizmo / 両手操作・参照バインド UI + Dual-AST Kernel・親子逆引き / 増分 catchup / アセット予算）
  - #621〜#633：S17〜S28（COW・Per-Entity Material・ComponentId 採番・Dual-AST 出力分離 + Handover バンドル・client-core + wasm32・サブツリー ACL + CJK・動的 uniform プール・Handover 本番結線・CrashPromote + Save 破壊制限・SimPatch 本番結線・モノリス解体・Dual-AST 汎用化）
  - 前回指摘の修正：Custom TLS 既定、通報 tombstone、OpenSSL ゲート、world fixture、`current/` 音声帯、CAS 503、オーバーレイ再投影、`system_ui` 分割
  - 依存：ash 3.39.2 → 3.40.0 → 3.40.1、phoenix / phoenix_live_view パッチ、serde 1.0.230、serde_json 1.0.157（いずれも既存依存の更新。新規依存は確認されず）
- 期間の速度: S1〜S28 の 28 スライスが 12-10〜12-11 の 2 日で 40 本超の PR としてマージされた。PR 運用自体は守られているが、1 本あたりのレビュー時間と文書反映が速度に追いついていないことが、当日のマイナスの多くの共通原因になっている。
- 作業ツリー: 前回評価文書のアーカイブ移動と第 2 評価者の当日文書が未コミット（本評価の前から。第 2 評価者の文書は開いていない）。本評価では評価文書 4 本以外を変更していない（実行ログと補助スクリプトは `target/eval-2026-12-12/` に出力）。

---

## 観点別の所見

### auth-server

#### ✅ プラス点
- 継続 +33（Refresh ファミリー回転・RS256 + `kid`・多軸 RL・ToS 版ゲート・`age_tier`）。期間中は依存パッチのみ。

#### ❌ マイナス点
- なし。

#### 💡 提案
- `decimal` / `hpax` アドバイザリの到達可能性メモつき更新、年齢区分の refresh 時再評価。

**小計: +33 / -0 = +33点**

### assets-server

#### ✅ プラス点
- 継続 +43。Prefab v2 のサブツリー保存と各軸の上限（新規 +2）。

#### ❌ マイナス点
- なし。

#### 💡 提案
- 読み取り系の緩い rate limit（継続）。`payload.ex` のモジュール文書に v2 の保証を書く。

**小計: +45 / -0 = +45点**

### world-server

#### ✅ プラス点
- 継続 +86。Save のコンポーネント全置換と検証（+2）、duplicate の出所検査（+2）。

#### ❌ マイナス点
- S25 の破壊的 Save 拒否が件数しきい値で、`verify_ripple/3` を通らず保証表にも無い（-2）。

#### 💡 提案
- Save の破壊防止を `verify_ripple(room_id, :save, ctx)` 経由に。co-editor 付与の正本を world に置く。

**小計: +90 / -2 = +88点**

### protocol/

#### ✅ プラス点
- 継続 +53。編集ワイヤの 12 op 化 + バッチと受信上限の同時追加（+3）、EditCommit の `op_chain_hash` と増分 catchup（+2・前回提案の実装）。

#### ❌ マイナス点
- なし。

#### 💡 提案
- `SceneSnapshot` を `RenderFrame` から専用キーへ分離。

**小計: +58 / -0 = +58点**

### client/shared-sim・client-core

#### ✅ プラス点
- 継続 +21。Dual-AST Kernel（+4・前回の目標項目）、SceneStore の第一級コンポーネント・COW・逆引き・複製リマッパ（+2）、client-core の `forbid(unsafe)` と wasm32 ゲート（+2）。

#### ❌ マイナス点
- なし（`undo_stack.rs` のプロセス全域 `static` は strengths で注記に留めた）。

#### 💡 提案
- SceneStore / Undo の性質テスト、Dual-AST の部屋全体予算。

**小計: +29 / -0 = +29点**

### client/host-server

#### ✅ プラス点
- 継続 +67。RBAC・保護ロック・サブツリー ACL の単一ロック評価（+3）、Dual-AST の host 結線（+2）、PlannedHandoverBundle と検疫（+2）、Grab と SoftLease の調停（+1）。

#### ❌ マイナス点
- snapshot queryable の全量構築・ロック競合・無制限（-2）。
- 交代時の `op_chain_hash` 照合が本番で `None`、候補選択未配線、Planned の fail-open 分岐（-1）。

#### 💡 提案
- `scene_rev` キーの封緘済み snapshot キャッシュとトークンバケット。world 由来の期待ハッシュを交代に渡す。

**小計: +75 / -3 = +72点**

### client/app

#### ✅ プラス点
- 継続 +89。共同 Undo / Redo の 32 バイト CAS（+3）、PBS / Toon / ACES とマテリアル契約（+3）、動的 uniform プール（+2）、Gizmo / 両手操作の純コア（+2）、Spatial Lens の拡張（+2）、Late Join RoomSnapshot（+1）。

#### ❌ マイナス点
- 肥大の移転。本番コード 3,000 行超が 6 ファイル、S27 の解体は名目に近い（-2・前回 -1 を superseded・再採点）。

#### 💡 提案
- Desktop / XR 共通のツール状態を client-core へ。kick / 共同編集者の付与を参加者一覧から。

**小計: +104 / -2 = +102点**

### relay-server / relay-agent / edge

#### ✅ プラス点
- 継続 +27。OpenSSL 版ゲートは前回減点の修正のため加点なし。

#### ❌ マイナス点
- なし。

#### 💡 提案
- mTLS の部屋束縛、マルチテナント名前空間（継続）。

**小計: +27 / -0 = +27点**

### テスト戦略

#### ✅ プラス点
- 継続 +43。音声 E2E の切断・鍵 epoch・ToS・負荷記録（+3）、テスト約 2,076 件への増加と否定系の厚み（+2）、wasm32 ゲート（+1）。

#### ❌ マイナス点
- `operator_prefs` の並行テストが Windows 全件実行で毎回 6 件失敗（-1）。

#### 💡 提案
- Windows ランナーでの週次 client テスト。SceneStore / Undo の性質テスト。

**小計: +49 / -1 = +48点**

### 可観測性

#### ✅ プラス点
- 継続 +13。

#### ❌ マイナス点
- なし。

#### 💡 提案
- snapshot 構築回数・所要時間・Dual-AST の予算超過回数をメトリクスにする。

**小計: +13 / -0 = +13点**

### エラーハンドリング

#### ✅ プラス点
- 継続 +9。

#### ❌ マイナス点
- なし（Planned の fail-open 分岐は host-server で計上）。

#### 💡 提案
- なし。

**小計: +9 / -0 = +9点**

### 変更容易性・保守性

#### ✅ プラス点
- 継続 +14。

#### ❌ マイナス点
- Sheet → Arena 写しに SimPatch 経路が加わり、`live_edit.rs` の文書が古い（-1・open）。
- `allow(dead_code)` 60 → 120 件、古い理由とモジュール文書のずれ（-1）。

#### 💡 提案
- 巨大ファイルと `allow(dead_code)` 件数の CI 出力。

**小計: +14 / -2 = +12点**

### 開発者体験（DX）

#### ✅ プラス点
- 継続 +10。前提ツール記載の修正は前回減点の解消のため加点なし。

#### ❌ マイナス点
- なし（前回 -1 は closed）。

#### 💡 提案
- ステップ時間と失敗理由の記録（継続）。

**小計: +10 / -0 = +10点**

### セキュリティ・配布可能性

#### ✅ プラス点
- 継続 +18。`cargo deny` advisories OK。

#### ❌ マイナス点
- なし。`hex.audit` の新アドバイザリと `main` の World CI 赤は記録のみ（依存更新は人に回す）。

#### 💡 提案
- 日次の `hex.audit` / `cargo deny` スケジュールジョブ。

**小計: +18 / -0 = +18点**

### プロジェクト全体設計

#### ✅ プラス点
- 継続 +27。45 本の PR がすべて PR 経由、前回指摘 12 件に P1 / P2 で対応。

#### ❌ マイナス点
- S1〜S28 が `architecture/` を 1 行も更新せず、自ら定めたスライス完了条件を破った（-3）。

#### 💡 提案
- PR テンプレートに「`architecture/` 更新 or 不要の理由」欄、`trust-boundary.md` に編集 op × 権限の表。

**小計: +27 / -3 = +24点**

---

## 同種 OSS との比較

| 軸 | 比較対象 | 所見 |
|:---|:---|:---|
| 論理実行器 | Resonite ProtoFlux / VRChat Udon / Roblox Luau | 同期値と局所値の区別を、ProtoFlux はユーザーに委ね、Udon は手動の同期指定で扱う。Dual-AST は出力の型（Ring 1 / Ring 2）で強制し、tick 予算とコンポーネント単位の書き込みレートを持つ。部屋全体の予算と停止理由の可視化は Udon / Luau の方が進んでいる（提案） |
| 共同編集 Undo | Google Docs（選択的 Undo）/ Figma（操作単位の Undo）/ Resonite（ローカル Undo のみ） | 32 バイトのハッシュ前提で「他人の上書き後は戻さない」を判定し、構造操作まで逆操作を持つ。Resonite より明確に強い |
| 編集権限 | Resonite（Permission Set・ロール）/ VRChat（ワールド作者のみ） | co-editor・保護ロック・サブツリー区画を単一ロックで全 op に掛ける。付与の正本が host のセッションにある点は Resonite のセッション権限と同等で、world に正本を置けば一段上になる |
| PBS / Toon | Bevy StandardMaterial / VRChat lilToon・Poiyomi | GGX・Smith・Schlick・ACES の基本形は Bevy と同等。Toon は影ぼかし・リム・アウトラインの基本機能。テクスチャ駆動の金属度・粗さは未対応（モジュール文書に明記） |
| 描画 uniform | Bevy の `DynamicUniformBuffer` / wgpu サンプル | 単一バッファ + 動的オフセット + デバイス上限からの容量決定で、定石どおり。インスタンシングはまだ無い |
| Late Join / 状態転送 | Photon Fusion（スナップショット + デルタ）/ Resonite（全同期） | 署名 + AEAD つきの疎 SceneStore スナップショットと `op_chain_hash` 連鎖の増分 catchup を持つ。送り手側のキャッシュと抑制が無く、Fusion の「tick 単位のスナップショット共有」に劣る |
| ドキュメント | Bevy（RFC + リリースノート）/ Godot（クラスリファレンス自動生成） | 保証 / 非保証のモジュール文書はこの両者より厳格だが、今回は機能追加の速度にコンポーネント文書と信頼境界表が追随しなかった |

---

## 次の一手（第1評価者の推奨順）

1. **`trust-boundary.md` に「編集 op × 発行者 × 検証箇所（host / world）× 失敗時の挙動」の表を足し、`client.md` / `world-server.md` / `protocol.md` / `current/` を S28 時点に合わせる。** PR テンプレートに `architecture/` 更新欄を置く。権限面の変更を外から検証できる状態に戻すのが最優先。
2. **snapshot 応答を `scene_rev` キーの封緘済みキャッシュにし、構築を COW 版からロック外で行い、`session_pub` 単位で抑制する。** Interest 進入は増分 catchup を優先する。
3. **Save の破壊防止を `verify_ripple(room_id, :save, ctx)` 経由に移し、件数ではなく権限（owner 以外の canonical despawn）で表す。** 保証表に「Save で拒否するもの」を書く。
4. **host 交代・CrashPromote に world 由来の期待 `op_chain_hash` を渡し、Planned でバンドルが解けない場合は fail-closed にする。** `select_best_crash_scene_candidate` を結線する。
5. **`operator_prefs` の epoch を注入可能にし、Windows でローカル CI を緑に戻す。** `decimal` / `hpax` は到達可能性のメモを付けて人の承認で更新し、日次の監査ジョブで `main` の赤を見逃さないようにする。
6. surface から Desktop / XR 共通のツール状態を切り出し、`allow(dead_code)` の理由をスライス ID つきで棚卸しする。

---

## 評価の前提

- 旧 Elixir 権威実行前提は使っていない。Dual-AST Kernel は Pure Rust の論理実行器として評価した。
- 目標のみの機能（音声 P2P・AEC・verifier の実エンジン・billing / market・OSC・Wake-on-Join・make-before-break 交代・Ring3 化 x0117〜x0119 等）は減点せず提案または対象外とした。非保証欄に明記されていても、**既定経路で走る性質**（snapshot の全量構築、既定 tick の Sheet → Arena 写しと SimPatch の二重経路）は減点対象にした。
- 依存アドバイザリは guardrails 上「人に回す」対象のため減点せず、`main` の CI 状態と到達可能性の所見を記録した。
- ライセンス境界: S25 の Save 規則は独自アルゴリズムではないため境界違反とはしていないが、拡張点（`RippleEngine`）を通らない配置を world の減点理由の一部とした。
