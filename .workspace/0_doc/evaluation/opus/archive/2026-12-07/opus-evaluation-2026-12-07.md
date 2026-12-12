# Alchemy — 総合評価レポート（第1評価者 Claude Opus 5.5 / 2026-12-07）

> 評価対象: `85d06e2`（fix(voice) #497 直後。当時の fix/497 の HEAD。現在の `main` `5194ee1`（#510 マージ）と同一ツリー）
> 前回（自系統）: `1e4937e`（2026-12-02）→ 今回まで **282 コミット**（x010d〜x0154 のスライス + #352〜#509 の修正）、514 ファイル・+70.1k / -6.5k 行
> 詳細: [weaknesses](opus-specific-weaknesses-2026-12-07.md) · [strengths](opus-specific-strengths-2026-12-07.md) · [proposals](opus-specific-proposals-2026-12-07.md)
> 回帰の起点: [自系統 2026-12-02 weaknesses](archive/2026-12-02/opus-specific-weaknesses-2026-12-02.md) · [まとめ 2026-12-02](../archive/2026-12-02/evaluation-2026-12-02.md)
> 第2評価者（`gpt/`）の文書と、`evaluation/` 直下のまとめ系（specific-* / evaluation-* / improvement-plan-*）は参照していない。判定はすべて当日コードの再読と実行に基づく。

## 総合点

| 項目 | 点 |
|:---|---:|
| プラス合計 | **+553** |
| マイナス合計 | **-7** |
| **正味** | **+546** |

> 前回は +504 / -12 = +492。プラスの増分 +49 は、音声安全帯（x0149〜x0154: 署名付き音声ワイヤ・DSP 安全コア・受信門番・RAM のみの通報リング・送信者帰属つき通報 API・WAN 音声 E2E）、年齢区分と ToS 版ゲート、接続監査ログ、XR フレームコアとエミュレータ。継続項目は据え置き、前回の減点を塞いだだけの修正には加点していない。マイナスは前回 12 点分のうち 10 点分が閉じ、2 件（各 -1）が部分解消で残り、新たに 5 点分を見つけた。最大は **Custom 接続がループバック以外でも既定で平文 HTTP に展開し、パスワードや音声通報を警告なしに送る**（-2）。

---

## 観点別スコア

| ブロック | 観点 | + | - | 正味 | 前回正味 |
|:---|:---|---:|---:|---:|---:|
| 運営側コア | auth-server | +33 | 0 | **+33** | +27 |
| 運営側コア | assets-server | +43 | 0 | **+43** | +43 |
| 運営側コア | world-server | +86 | 0 | **+86** | +73 |
| 共通契約 | protocol/ | +53 | 0 | **+53** | +49 |
| 共通契約 | client/shared-sim | +21 | 0 | **+21** | +21 |
| ホスト端末 | client/host-server | +67 | 0 | **+67** | +64 |
| ホスト端末 | client/app（音声クレート・HostSupervisor 含む） | +89 | -3 | **+86** | +70 |
| ホスト端末 | launcher/ | — | — | **対象外（退役）** | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent | +27 | 0 | **+27** | +26 |
| 横断 | テスト戦略 | +43 | -1 | **+42** | +36 |
| 横断 | 可観測性 | +13 | 0 | **+13** | +11 |
| 横断 | エラーハンドリング | +9 | 0 | **+9** | +9 |
| 横断 | 変更容易性・保守性 | +14 | -1 | **+13** | +13 |
| 横断 | 開発者体験（DX） | +10 | -1 | **+9** | +9 |
| 横断 | セキュリティ・配布可能性 | +18 | 0 | **+18** | +18 |
| 横断 | プロジェクト全体設計 | +27 | -1 | **+26** | +23 |
| | **合計** | **+553** | **-7** | **+546** | **+492** |

Optional Profile（billing / market-server）はディレクトリ未設置のため評価対象外。`launcher/` は git 管理外で、責務は `client/app/src/host_supervisor.rs` で評価した。Proprietary（pgvector 検疫・Spot-Check 統計）は OSS ツリーに求めていない。音声系の新クレート（`client/audio-core` / `audio-io` / `voice-clip` / `voice-bus` / `voice-e2e-probe`）は client エンドポイントの一部として client/app ブロックで評価した。

---

## 一言でいうと

前回の弱点 9 件のうち 7 件が、改善方針に書いたとおりの形でコードに落ちた。XR キーボードは「秘密フィールドは SendInput を使わない」純関数と「注入直前に前景 HWND を照合する」二重の門になり、Dispatcher はタイマー 1 本を「kick 100 回」のテストで固定し、kick 対象が active host なら同じ CAS で lease / claim / overlay まで消え、despawn は preflight と補償で SceneStore と物理の存在集合を揃えた。

そのうえで、この 5 日間で最も大きく伸びたのは**音声の安全設計**。送信者署名つきの固定バイナリ canonical bytes、AEAD より前にミュート相手を捨てる受信門番、聴覚安全のための最終段リミッタ、未成年は無効化できない遮蔽、常時録音ではなく RAM のみ・本人が明示したときだけ切り出す 60 秒リング、そして world が「自分の発行台帳 + 送信者の署名」で帰属を検証してから保存する通報 API。これを auth の年齢区分、world の入口ゲートと P2P 不可、relay の音声 ACL と 4 層で一貫させ、本番と同じ voice-bus を使う WAN E2E で 5 シナリオを縛った。VRChat / Resonite が運営の裁量で処理している領域を、検証可能な形で設計している。

穴は**新しく作った接続経路と、急成長に追いつかない周辺**に出た。Custom 接続はスキーム無しのホストを常に `http://` に展開し、資格情報を平文で送る。world の音声ベクタテストはコンテナ外のパスを読むためローカル CI で必ず落ち、README の前提ツールは cmake / OpenSSL 3.4 の要件に追いついておらず、「コード実態ベース」の地図は音声帯を 1 行も載せていない。`system_ui/mod.rs` は 6,645 行まで膨らんだ。

---

## 前回からの変化（回帰判定 A）

### 自系統 2026-12-02 のマイナス（9 件・-12）

| # | 前回項目（点） | 判定 | 根拠（当日再読） |
|:---:|:---|:---|:---|
| 1 | relation outbox の Dispatcher が kick のたびにポーリング連鎖を増やす（-2） | **closed** | `kick/0` は別メッセージ `:kick` を送り、`handle_info(:kick, …)` は `schedule/1` を呼ばない（`dispatcher.ex` L31-40, L71-75）。周期タイマーは `timer_ref` 1 本で、再予約前に `cancel_timer` し、既に配送済みなら滞留した `:drain` を捨てる（L77-95）。「kick 100 回でもタイマー 1 本」のテスト（`world_notify_test.exs` L215-227） |
| 2 | kick 対象が active host なら lease / claim が残る（-1） | **closed** | deny + rotate と同じ CAS で、`active_host_sub` が deny 集合に入っていれば dormant・lease / claim クリア・overlay クリア（`room_key.ex` L88-131, L312-347）。冪等パスでも残った claim を掃除。`renew_host_lease` / `ensure_active_host` / `authorize_host_role` が deny を再確認（`lease.ex` L76-84, L162-184, L223-227）。否定系テスト（`room_controller_test.exs` L3188, L3257） |
| 3 | live despawn 失敗時に SceneStore と物理がずれる（-1） | **closed** | `preflight_live_despawn` を overlay HTTP / XPBD 副作用の前に呼び（`live_edit.rs` L681-719、`inventory_despawn.rs` L321）、`NoteLiveDespawn::Failed` 時は削除前のスナップショット `compensate_entry` で物理を戻す（`host_loop.rs` L557-598, L1146-1189）。存在集合一致のテスト（`live_edit.rs` L1609、`sim/mod.rs` L1743） |
| 4 | XR 仮想キーボードがパスワードを前景未確認で SendInput（-3） | **closed** | 純関数 `plan_keyboard_event` が秘密フォーカスでは常に Direct（`keyboard_sink.rs` L27-66・テスト L81-101）。`is_secret` は Password と新設の PasswordConfirm の両方（`dash/state.rs` L145-147）。注入は `inject_key` 直前に `companion_is_foreground`（`GetForegroundWindow` 照合）を通し、不一致なら捨てて UI に通知（`ime_bridge_win.rs` L57-61, L352-361、`ime_flow.rs` L95-142, L189）。照合は純関数 `foreground_allows_inject` でテスト（`ime_bridge.rs` L79-90, L187-202） |
| 5 | Dash 分割の一方で `system_ui/mod.rs` / `desktop/mod.rs` が膨張（-1） | **partial → -1** | 入力経路の判断は `keyboard_sink` / `focus` / `ime` に切り出され、`dash/mod.rs` は 3,006 → 1,290 行。残件: `system_ui/mod.rs` が 3,846 → 6,645 行（本体 L2127 → L2828）、`desktop/mod.rs` 2,575 → 2,808 行、`session_flow.rs` 2,092 → 2,637 行 |
| 6 | 新ワイヤ E2E の lod / edit 未検査・ACL 突合が CI 未配線（-1） | **closed** | trust-probe に lod 正系 / guest put 不達・guest EditProposal 到達・偽 EditCommit 破棄（`trust-probe.rs` L1089-1297）。突合スクリプトは `need_tag` を lod / edit / audio / voice に拡張（`check-wan-acl-e2e-coverage.sh` L66-95）し、`e2e-compose.yml` L91, L134・`smoke-compose-*.sh`・`Makefile` L74 から実行。タグの grep 方式自体は残る（実ロジックは probe 側に存在することを確認） |
| 7 | 状態表現 4 系統の並走・SimArena は毎 tick 写すだけ（-1） | **partial → -1** | `scene_store_sim_arena.md` §9 に期日（Ring3 化 2027-01-31 以降・`sim_pages` 2027-03-31）と EpochSheet 引退の 4 条件、写しコストの別カウンタ（`sim/mod.rs` L32-33, L202-208）。残件: x0117〜x0119 は planned、既定 tick の二重化は継続 |
| 8 | auth / world のローカル CI が開発用ボリュームを共有（-1） | **closed** | `alchemy-ci-{auth,world}-{deps,build}` を `-v` で差し、先頭で `mix clean --deps`（`ci.sh` L81-91, L134-143）。当日の auth / world の失敗は別原因（hex.audit のアドバイザリ・コンテナ外パス）で、ボリューム競合の兆候は無い |
| 9 | trust-boundary に kick 拒否リストと relation outbox の行が無い（-1） | **closed** | world kick / `denied_subs` 行（`trust-boundary.md` L83）・auth `relation_outbox` 行（L92）・スライス表の x010e / x0111 / x0115（L141-143） |

**集計（自系統 9 件）: closed 7 / partial 2 / open 0 / superseded 0**

### まとめ 2026-12-02 の相違表（10 行・参考）

| 前回まとめ項目（採用点） | 判定 | 根拠 |
|:---|:---|:---|
| XR SendInput 資格情報（-3） | **closed** | 上表 #4 |
| kick × active host（-2） | **closed** | 上表 #2 |
| despawn の SceneStore 分岐（-2） | **closed** | 上表 #3 |
| Dispatcher タイマー増殖（-2） | **closed** | 上表 #1 |
| Verifier / overview の Spot-Check 期待の不一致（-2・第2評価者由来） | **closed** | `World.Verifier.verify_ripple/3` + `RippleEngine` Behaviour（既定 Noop）に改名し、moduledoc に「ライブ Frame の正しさは追わない・本番の呼び出し元はまだ無い」（`verifier.ex` L5-25）。旧 `audit_engine.ex` / `noop_audit_engine.ex` は削除。`LICENSE` L28・README L225・overview L117 / L201 も B 案の表現 |
| lod / edit E2E（-1） | **closed** | 上表 #6 |
| coordinator 肥大（-1） | **partial** | 上表 #5 |
| 4 系統状態並走（-1） | **partial** | 上表 #7 |
| auth / world CI volume（-1） | **closed** | 上表 #8 |
| trust-boundary kick / outbox（-1） | **closed** | 上表 #9 |

**集計（まとめ 10 行）: closed 8 / partial 2 / open 0 / superseded 0**

前回の改善方針に書いた手順（純関数への切り出し・否定系テスト・同 CAS での原子化・別カウンタ・正本への行追加）が、ほぼ文面どおりに実装されている。部分解消の 2 件はいずれも「計画した範囲は実装したが、別の場所に同じ問題が移った / 期日待ち」型。

---

## 当日の重大度上位マイナス

1. **Custom 接続がループバック以外のホストでも既定で平文 `http://` / `tcp/` に展開し、パスワード・refresh token・Room Token・音声通報を警告なしに送る** `-2`（新規・client/app）
2. **world の音声ベクタテストがコンテナ外の `protocol/testdata` を読み、ローカル CI で 3 件必ず FAIL（GitHub Actions とだけ一致）** `-1`（新規・テスト）
3. **前提ツールの記載遅れ（cmake・C ツールチェーン・`libasound2-dev`・relay-agent の OpenSSL 3.4+）** `-1`（新規・DX）
4. **「コード実態ベース」の現行コード地図に音声帯が 1 行も無い** `-1`（新規・全体設計）
5. **`system_ui/mod.rs` が 6,645 行（本体 +700 行）** `-1`（部分解消・client/app）

次点: 状態表現 4 系統の並走（-1・期日待ち）。

---

## ローカル CI / テスト実行結果（2026-12-07・Windows ネイティブ + Git Bash + Docker Desktop）

コマンド: `./.scripts/ci.sh all`（Git Bash・ログは `target/eval-2026-12-07/ci-all.log`）→ 失敗ステップごとに原因を切り分けて再実行・診断実行。

| ステップ | 結果 | 原因の切り分け・備考 |
|:---|:---|:---|
| client `cargo fmt --check` | PASS | |
| client `cargo clippy` / `build` / `test`（`ci.sh` のまま） | **FAIL** | **環境起因**。実行環境のサンドボックスが `CARGO_TARGET_DIR` を `%TEMP%\cursor-sandbox-cache\…` に向けており、`opusic-sys`（x0150 の libopus 同梱ビルド）の cmake → MSBuild が一時ディレクトリ配下で `DirectoryNotFoundException`（tlog）になった。コードの不具合ではない |
| 同上（`CARGO_TARGET_DIR=client/target` で再実行） | **PASS** | clippy `-D warnings` / build PASS。test **1712 passed, 0 failed, 2 ignored**（app 765・host-server 316・shared-sim 238・audio-io 118・voice-bus 73・audio-core 68・voice-clip 39・ui-core 30・trust 21・ui-text 19・zenoh-connect 17・vcs-store 7・e2e-probe 1） |
| client / relay-agent `cargo deny` | SKIP（ローカル未導入） | GitHub Actions の `cargo deny` ジョブは当日 main で success |
| relay-agent fmt / clippy / build | PASS | |
| relay-agent test | **FAIL（31 / 32）** | **環境起因**（ただし記載ずれは DX -1）。Git Bash 同梱 OpenSSL 3.2.3 が `x509 -not_before` を知らない（3.4+ のオプション）。GitHub Actions（ubuntu-26.04）では 32 / 32 PASS を当日ログで確認 |
| protocol `cargo test` / protoc schema compile | PASS | **165 tests** |
| auth（Docker: deps.get / hex.audit / format / compile -Werror / credo --strict / ecto / test） | **FAIL** | **依存起因**。`mix hex.audit` が `ash 3.39.1`（EEF-CVE-2026-137446・LOW「generic action の transaction hook が認可前に走る」）で exit 1。auth は generic action も policies も使っておらず悪用経路は無い。GitHub Actions の Auth Server CI は当日 02:35Z に success なので、その後にアドバイザリが公開されたと推定。依存更新は guardrails 上「人に回す」。**診断実行**（hex.audit の結果を記録したうえで残りのゲートを実行）: format / compile / credo PASS、**200 tests, 0 failures** |
| world（Docker: 同上） | **FAIL** | (1) 依存起因: 上と同じ `ash` で hex.audit exit 1。(2) **コード起因**: 診断実行で format / compile / credo PASS、**437 tests, 3 failures**。3 件とも `World.AudioWireVectorTest` が `/protocol/testdata/audio/*.hex` を読めない File.Error（compose が `protocol/` をマウントしない）→ weaknesses テスト戦略 -1 |
| assets（Docker・`mix clean --deps` 込み） | PASS | **251 tests, 0 failures** |
| shared/alchemy_*（Docker） | PASS | auth_client 18 / client_ip 9 / rate_limit 7 |
| prod compose config | PASS | |
| **RESULT（`ci.sh all`）** | **FAILED** | 内訳: 環境起因 2（Rust のサンドボックス target・ローカル OpenSSL）、依存起因 1（ash アドバイザリ・auth / world 共通）、コード起因 1（world のテストパス） |

実行しなかったもの（環境制約）:

- `make ci-e2e`（ヘルメティック Compose E2E）と WAN host / 音声 E2E：スタック起動と Linux ランナー前提の長時間ジョブのため未実行。代わりに `gh` で当日 main の GitHub Actions を確認し、**E2E Compose（x001f / x0070 / x0087）success**（2026-12-07T05:25Z、HEAD `85d06e2`）、**Rust CI 全 8 ジョブ success**（fmt & clippy・build・test・cargo deny・wasm32・android・forbid(unsafe)・relay-agent）を記録した。
- `make ci-fuzz`：GitHub Actions 側のジョブ。定義のみ確認。
- XR 実機・音声実デバイスでの手動確認。音声は voice-e2e-probe の定義と Null / ヘッドレスデバイスのテストで評価した。

---

## git の状態

- HEAD: `85d06e2`（fix(voice) #497）
- 前回 `1e4937e` から 282 コミット。主な流れ:
  - x010d〜x0116：前回改善計画（XR キーボード前景確認・kick × active host・auth バースト RL・despawn 補償・Dispatcher 単一タイマー・Verifier B 案・lod / edit E2E + ACL CI・auth / world CI ボリューム・trust-boundary 行・Sheet → Arena 計測）
  - x011a〜x011c・x0120〜x0125：入力 / Dash / network 分割、overlay 空天井回復、XR フレームコア分離・エミュレータ・PCVR 導線
  - x0126〜x0129・x0130〜x0143・#465：Step1 接続プロファイル（Custom / Recent / Advanced / Settings）、G0 グラス・テーマ・クローム群、Dash クロームの ui-core 移管
  - x012a：Inspector POS の揮発スクラブ
  - x0144〜x0148：ゾーニング（年齢区分 JWT・コンテンツレーティング・昇格 rotate・未成年 UI）
  - x0149〜x0154：音声安全帯（ワイヤ契約・ToS 版ゲート・P2P 門番・接続監査ログ・relay 音声 ACL・DSP 安全コア・通報リング・Opus / cpal・voice-bus・遮蔽 UI・通報 API / UI・WAN 音声 E2E）
  - #352〜#509：手動 QA 由来の修正（SMTP 依存・ログイン貼り付け・kick 後のセッション追い出し・handover 時の host 維持・SparseSet メモリ・出力ストリーム一時エラー等）
- 新規依存: `cpal`・`opus`（人の承認日 2026-12-06 とライセンス・ビルド要件を `client/Cargo.toml` に記録）、`gen_smtp`（auth・Swoosh SMTP アダプタの必須依存として `mix.exs` に用途コメントのみ。承認日の記録は無い）
- 作業ツリー: 前回評価文書のアーカイブ移動と `evaluation.mdc` の変更が未コミット（本評価の前から）。本評価では評価文書 4 本以外を変更していない（実行ログと補助スクリプトは `target/eval-2026-12-07/` に出力）。

---

## 技術評価層の所見（ブロック別講評）

### auth-server（+33 / 0）

ToS 版ゲートの責務分担が見事。auth は同意済み版を JWT に載せるだけで古さを判断せず、world が要求版と完全一致で照合する。再同意で発行し直す JWT は提示 JWT の `exp` を超えず、1 秒の床すら作らない。前回の Dispatcher は直り、滞留メトリクスまで出た。当日の hex.audit 失敗は外部要因で、悪用経路も無い。

### assets-server（+43 / 0）

変化は小さい修正 2 件のみ。当日マイナスなし、ローカル CI も初回から通った。

### world-server（+86 / 0）

最も伸びたブロック。音声通報 API は「検証してから保存・受付済み = 永続化済み・冪等・署名と発行台帳による帰属・取得前の監査行」をすべて満たし、未信頼バイトは別バイナリの Port で境界パースする。接続監査ログは列リストを閉じ、帰属列と IP 等の詳細列で参照 API を分け、書けなければ資格情報を返さない。コンテンツレーティングは 1 述語で 7 つの入口に掛かり、visibility の後に置いて「見えない部屋のレーティングを漏らさない」順序まで考えている。前回の kick × active host も同 CAS で閉じた。入口の門が controller の各アクションに並ぶ形は、提案（AccessGate）として挙げた。

### protocol（+53 / 0）

音声ワイヤ契約は、ドメイン分離・ワイヤに載せない文脈の署名・全フレームが揃ったときだけ監査可能なチェックポイント・アロケーションなしの受信経路を、テストと Rust → OTP の共有ベクタで固定した。引き続き最も安定した層。

### client/shared-sim（+21 / 0）

SparseSet のメモリ不具合（#504）を修正。新しい設計の追加は無く、Ring3 化は期日待ち。

### client/host-server（+67 / 0）

despawn の補償で前回の弱点を閉じ、kick 後の追い出しと揮発スクラブを、既存の検証レーン（AEAD + Ed25519 + Session 束縛）に乗せて足した。

### client/app（+89 / -3）

音声系 4 クレートは、リアルタイム音声の鉄則（コールバックで確保・ロックしない）、聴覚安全（最終段リミッタ・NaN ゼロ化）、モデレーション（Fast Discard・署名・RAM のみのリング）、未成年保護（強制遮蔽）を、それぞれ 1 ファイル 1 保証で実装した。XR のフレームロジックを OpenXR 非依存にしてエミュレータで回せるようにしたのも、実機頼みの回帰を減らす良い投資。一方、Step1 の Custom 接続は「打ったホストを http に展開する」という開発者向けの便利さを、リモートの本番サーバーにもそのまま適用してしまった。`system_ui/mod.rs` は分割した分だけ別の機能が流れ込み、本体が 700 行増えた。

### relay-server / relay-agent / edge（+27 / 0）

音声だけを対称の put / subscribe にし、許可を厳密なキー族に限った。CN 単位 ACL の限界（sub セグメントの偽装）を設定コメントで認め、権威は署名だと書いている。relay-agent の OpenSSL 版要件の記載ずれは DX で計上。

### 横断

- **テスト**: client 1712・world 437・auth 200・protocol 165・assets 251・shared 34・relay 32。音声の WAN E2E は本番と同じ voice-bus で 5 シナリオを縛る。world のベクタテストのパス依存だけがローカルとの parity を崩した。
- **可観測性**: outbox 滞留と Sheet → Arena 写しのコストが数字で見えるようになった。
- **エラーハンドリング**: 新エラーが `FallbackController` の表に揃って入った。通報の部分失敗を accepted と返さない設計は world で評価。
- **保守性**: 新クレートすべてが保証 / 非保証のモジュール表を持つ。状態表現の並走は期日待ち。
- **DX**: CI ボリュームは直ったが、前提ツールの記載が x0150 / relay-agent の実要件に追いついていない。
- **セキュリティ**: 既存の信頼チェーンは維持。hex.audit は新アドバイザリを当日検出してゲートとして機能した。新しい弱点は Custom 接続の平文（client/app で計上）。
- **全体設計**: 音声安全帯の 6 スライスは、保証表を持つ正本へ同日に反映された。新設した現行コード地図だけが追随していない。

---

## 同種 OSS との比較

| 軸 | 比較対象 | 所見 |
|:---|:---|:---|
| 音声モデレーション | VRChat（運営が受け取った通報音声を信頼）/ Discord（サーバー側録音なし・通報はテキスト中心） | 送信者の Ed25519 署名と world の発行台帳の両方で帰属を検証し、でっち上げ・詐称の通報を機械的に弾ける。部分欠落を `:partial` と明示する点も含め、両者より検証可能性が高い |
| 聴覚安全・迷惑行為対策 | VRChat Safety System（Personal Space・ミュート・ブロック）/ Resonite のユーザー単位音量 | 最終段ハードリミッタ・AEAD 前の Fast Discard・未成年は無効化できない遮蔽で、既定安全側に倒している。AEC / ML ノイズ抑制はまだ無い |
| リアルタイム音声実装 | WebRTC（libwebrtc）/ Mumble | ジッタバッファ・VAD / DTX・Opus・ロックフリーなデバイスリングという構成は Mumble に近い規模。無確保をテストで固定している点は一般的な OSS より厳密 |
| 年齢区分 | VRChat の年齢確認（外部 ID 検証）/ Roblox の年齢帯 | 申告ベースで実年齢は証明しない（明記）。その代わり auth → world → relay → client の全層で fail-closed に適用し、P2P を一律禁止して IP 露出を防ぐ |
| 監査ログ | Matrix Synapse の client IP 記録 / Discord の Trust & Safety | 帰属列と IP 等の詳細列で参照 API を分け、通報スナップショットには IP を載せない。保持期間・開示 / 削除の運用文書は未整備（提案） |
| 輸送セキュリティ | Element（http ホームサーバーに警告）/ Mastodon クライアント（https 必須） | Official は TLS 固定だが、Custom はスキーム無しを常に http に展開し警告も無い。ここは両者に劣る |
| 信頼モデル | Resonite（ユーザー host 権威）/ VRChat（owner client 権威） | B 案（ライブは host 信頼・波及は world 検証）をコードの名前（`RippleEngine`）と商用境界の文言まで揃えた |
| XR テスト | Godot XR Tools のシミュレータ / Meta XR Simulator | バックエンド非依存のフレームコア + feature のエミュレータで、HMD 無しの回帰を可能にした |

---

## 次の一手（第1評価者の推奨順）

1. **Custom 接続の平文既定をやめる**。スキーム無しの非ループバック / 非 LAN 入力は `https://` に展開し、平文の明示時は Connect・ログイン・通報の前に確認を挟む。trust-boundary に client → auth / world の輸送路の行を足す。修正量は小さく、資格情報の経路を閉じる。
2. **ローカル CI を緑に戻す**。world の compose / `ci.sh` に `protocol/testdata` を読み取り専用でマウントし、`ash` のアドバイザリは影響判定を記録したうえで人の承認を得て更新する（ゲートは緩めない）。
3. **前提ツールの記載を実要件に合わせる**。README・`wsl-setup.sh` に cmake / C コンパイラ / `libasound2-dev`、relay-agent / world の mTLS 発行に OpenSSL 3.4+ を書き、relay-agent は起動時に版を検査する。
4. **現行コード地図に音声帯を反映し、スライス完了条件に `current/` の更新を加える**。
5. `system_ui/mod.rs` を画面ごとの状態機械に分け、テストを別ファイルへ移す。x0117（Arena Work への直接書き）を期日どおり開ける。

---

## 評価の前提

- 旧 Elixir 権威実行前提は使っていない。
- 目標のみの機能（音声 P2P・AEC・verifier の実エンジン・billing / market・Dual-AST Kernel / OSC・Wake-on-Join・make-before-break 交代・Ring3 化 x0117〜x0119 等）は減点せず提案または対象外とした。非保証欄に明記されていても、**既定経路で走る性質**（Custom の http 展開・既定 tick の Sheet → Arena 写し）は減点対象にした。
- 前回の減点を塞いだだけの修正には加点していない（XR キーボード・Dispatcher・kick × active host・despawn・lod / edit E2E・CI ボリューム・trust-boundary 行）。前回提案を実装したもの（outbox 滞留メトリクス・Verifier 改名・client のミュート / ブロック）は加点した。
- `ash` のアドバイザリは、悪用経路が無いこと（generic action / policies 不使用）と、依存更新が guardrails 上「人に回す」対象であることから減点しなかった。ローカル CI の失敗としては記録した。
- 第2評価者の文書と当日まとめ系は読んでいない。判定はすべて当日コードの再読と実行に基づく。
