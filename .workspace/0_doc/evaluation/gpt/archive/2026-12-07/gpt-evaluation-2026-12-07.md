# 第2評価者 GPT-6.2 Sol

- 評価日: 2026-12-07
- 対象コード: `fix/497-voice-output-stream-lost` の `85d06e2`（現在の `main` `5194ee1` と評価対象のツリーは同一）。前回対象 `1e4937e` 以降 282 コミット。評価対象サービス・クレートに未コミットのソース変更なし。
- 参照の範囲: 第1評価者（`opus/`）の文書と、`evaluation/` 直下のまとめ系は参照していない。判定は当該コードの再読と実行に基づく。
- 詳細: [プラス点](gpt-specific-strengths-2026-12-07.md) · [マイナス点](gpt-specific-weaknesses-2026-12-07.md) · [提案（0点）](gpt-specific-proposals-2026-12-07.md)

## 総評

**+96 / -13 = 83点**。前回の重要課題だった kick 後の active-host 残留は原子的な解除で塞がった。ライブ計算を証明しない Verifier 方針もコードと設計正本が揃った。LOD／Edit は配送を観察する probe が増え、音声はライブのミュートと通報証拠の帰属を分離している。次に固めたいのは、**成功した遠隔書込みのあとで部分失敗した場合の収束**。オーバーレイ脱スポーンはワールドと端末で、通報は証拠ストアと DB で回復の最後の一手が足りない。

前回の自系統は +96 / -8 = 88点。今回は同じ項目への配点を反復したものではなく、既存指摘の改善と同時に、新しい通報ライフサイクル・依存監査・ローカルツール互換性を採点した。点数差を実装全体の後退率とは見なさない。

## ブロック別スコア

| ブロック | 加点 | 減点 | 正味 | 根拠の要約 |
|:---|---:|---:|---:|:---|
| 運営側コア — auth-server | +11 | 0 | 11 | ID・トークン寿命、規約交換、outbox、認証／S2S 境界 |
| 運営側コア — assets-server | +11 | -1 | 10 | CAS／Quota、読取根拠、実装済み VCS。local I/O 障害の分類が弱い |
| 運営側コア — world-server | +16 | -2 | 14 | Seal・lease・入室ゲート・音声監査。競合後の証拠削除は再試行が抜ける |
| 共通契約 — protocol | +9 | 0 | 9 | Wire pin、デコード境界、署名済み音声ワイヤ |
| 共通契約 — shared-sim | +8 | -1 | 7 | SparseSet・LBVH・再利用。複数の実行／編集／公開投影の同期コスト |
| ホスト端末 — host-server | +9 | -2 | 7 | 入室ゲート、固定 60／30Hz 分離、配信回復。脱スポーンの収束は部分修正 |
| ホスト端末 — client/app・HostSupervisor | +14 | 0 | 14 | 親子プロセス、描画、XR、音声の故障分離と復旧 |
| 転送・公開エッジ — relay-server／relay-agent／edge | +8 | -2 | 6 | role ACL・独立証明書発行・Tunnel。OpenSSL 対応条件が不正確 |
| 横断評価 — テスト・DX・運用・保守 | +10 | -5 | 5 | WAN 検証、配布、観測、信頼境界。依存監査・Docker fixture・Dash・文書に残件 |
| **合計** | **+96** | **-13** | **83** | **+96 / -13 = 83点** |

- 独立 Launcher は廃止。移譲済みの機能だけを HostSupervisor に計上し、二重採点しない。Optional Profile の billing／market は評価対象外。
- 評価ルールに残る Spot-Check の例示は、現行の目標正本・ライセンス境界・実装が採用した B 案と区別した。未実装の Dual-AST、分散連合、Wake-on-Join、完全なホスト移譲、20／30／60Hz の選択機能、マルチプラットフォーム展開、私有検疫アルゴリズムは減点していない。一方、現行で動く Spatial VCS・音声・描画補間の部分は実装範囲だけを採点した。
- 門番・秘密・品質ゲートを弱める改善は採用しない。依存監査で検出した認可関連依存の更新判断は人に回す。今回のルール差分は評価者名だけで、採点基準側の回帰（B）は該当なし。

## 前回からの解決確認

### 自系統（2026-12-02 の weaknesses、全5項目）

| 前回のマイナス点 | 判定 | 現行点・直接確認した根拠 |
|:---|:---|:---|
| kick 後の既発行 host Token・lease 継続（-2） | **closed** | 0。deny＋鍵世代更新と同じ CAS で対象ホストを dormant にして lease／claim・overlay を消す。renew／ensure が deny を見て、renew の UPDATE も active な同一 sub に限定する。回帰テストが kick 後の拒否と owner takeover を確認する定義。`world-server/lib/world/rooms/room_key.ex:300-349`、`world-server/lib/world/rooms/lease.ex:162-245,791-808`、`world-server/test/world_web/controllers/room_controller_test.exs:3188-3245` |
| Spot-Check 断念後も overview と公開 Behaviour が旧保証（-2） | **closed** | 0。overview のライブ再検査保証を撤回し、実コードの `World.Verifier` は `RippleEngine`／`NoopRippleEngine` を解決するだけ。未配線と非保証を明記。`world-server/lib/world/verifier.ex:1-25`、`world-server/lib/world/verifier/ripple_engine.ex:1-13`、`.workspace/0_doc/architecture/overview.md:117,201,253-256` |
| sparse 反映失敗後の despawn 不整合（-2） | **partial** | **-2**。正本由来は sparse 先行、オーバーレイは事前検査＋ XPBD 復元まで前進。残件は world DELETE 成功後に共有ビュー・sparse・物理を確実に収束させること。`client/host-server/src/host_loop.rs:521-618,1140-1213`、`client/host-server/src/inventory_despawn.rs:299-361,374-405` |
| LOD／Edit の WAN E2E が配送を検査しない（-1） | **closed** | 0。Probe は LOD の双方向条件（host から配送、guest 発は非配送）、EditProposal の配送、配送された不正な EditCommit の署名拒否・tip 不変を観察する。EditCommit の受理判定は probe 側で、UI 実機検証ではない。本番構成全体の差分比較は元の「配送を検査しない」と別に 0点提案。`client/trust/src/bin/trust-probe.rs:1094-1437`、`.scripts/smoke-compose-wan-e2e.sh:209-270`、`.github/workflows/e2e-compose.yml:120-155` |
| 主要 coordinator が抽出後も広い（-1） | **partial** | **-1**。Dash の入口、sim、network 本体は抽出済みで、ファイル総行数にはテストが大きく含まれる。残件は `dash/state.rs` の接続・資格情報・入室の横断可変状態。`client/app/src/system_ui/dash/mod.rs:16-25,324-325`、`client/app/src/system_ui/dash/state.rs:1217-1333,1482-1665`、`client/host-server/src/network_worker/coordinator.rs:67-135`、`client/host-server/src/sim/mod.rs:67-70,523-524` |

**集計（自系統）: closed 3 / partial 2 / open 0 / superseded 0。**

### 前回まとめの採用マイナス（自系統と重複しない5項目）

| 前回のマイナス点 | 判定 | 現行点・直接確認した根拠 |
|:---|:---|:---|
| XR `SendInput` の資格情報経路（-3） | **closed** | 0。秘密欄を直接書込みに限定し、一般文字の注入は前景 HWND を確認する。Win32 の前景照会と OS 注入を原子的にする保証まではないが、秘密欄自体は経路を使わない。`client/app/src/system_ui/keyboard_sink.rs:28-65,73-104`、`client/app/src/surface/desktop/ime_bridge_win.rs:57-63,352-374` |
| Dispatcher のタイマー増殖（-2） | **closed** | 0。`handle_info(:kick, …)` は `schedule` しない。定期タイマー参照と滞留メトリクスを保持。`auth-server/lib/auth/world_notify/dispatcher.ex:52-95,123-134` |
| 4 系統の状態並走（-1） | **open** | **-1**。同期の可観測性は向上したが、publishing でも Sheet、Arena、編集 ledger、Grab／SlotGraph を同期する構成は続く。`client/host-server/src/live_edit.rs:96-144`、`client/host-server/src/sim/mod.rs:144-209`、`client/host-server/src/sim/epoch.rs:905-970` |
| auth/world の開発ボリュームと CI の競合（-1） | **closed** | 0。二つとも、開発 compose の名前とは別の CI 専用ボリュームへ上書きした。これで同一サービスの複数の CI 実行同士まで分離されるわけではない。`.scripts/ci.sh:73-90,121-144`、`auth-server/docker-compose.yml:40-48`、`world-server/docker-compose.yml:33-38` |
| trust-boundary の kick／outbox 欠落（-1） | **closed** | 0。文書の記載追加に加え、kick の同一 CAS と outbox の timer 分離をコード再読で照合。`.workspace/0_doc/architecture/trust-boundary.md:83,92,136-143`、`world-server/lib/world/rooms/room_key.ex:309-349`、`auth-server/lib/auth/world_notify/dispatcher.ex:52-86` |

**集計（重複なし計10項目）: closed 7 / partial 2 / open 1 / superseded 0。** 起点は [自系統の前回詳細](archive/2026-12-02/gpt-specific-weaknesses-2026-12-02.md) と [前回まとめ](../archive/2026-12-02/evaluation-2026-12-02.md)。前回まとめに載る「その前の回」の既解決項目は今回の分母に再加算していない。

## ローカル CI／個別検証

単体・統合・実機を区別して記録する。個別テストの通過で、失敗した監査や未実行の E2E を上書きしない。

| 対象・コマンド | 結果 | 切り分け |
|:---|:---|:---|
| client: `cargo fmt --all -- --check`、`cargo clippy --workspace --locked -- -D warnings`、`cargo build/test --workspace --locked` | **PASS**：1,712件、失敗0、無視2 | 最初は `opusic-sys` の CMake/MSBuild の一時パスで `MSB6003`（C コンパイラ検査中にディレクトリ不在）。短い `CARGO_TARGET_DIR=client/target` 相当で再実行して通過し、初回は環境起因と判断。 |
| protocol: `cargo test --locked --quiet`、`.scripts/ci.sh protocol` | **PASS**：184件、失敗0、無視0。`protoc` も PASS | 2回同結果。合計に二重計上なし。 |
| relay-agent: 整形、Clippy、build、`cargo test --locked --quiet` | 整形・Clippy・build **PASS**、テスト **FAIL**：31件成功、1件失敗 | Windows で選択された OpenSSL 3.2.3 が `x509 -not_before` を受け付けない。直接原因はツール差、README の対応条件の不足は採点対象。 |
| auth: Docker で個別実行 | 依存監査 **FAIL**／整形・compile・Credo・最終テスト **PASS**：200件、失敗0 | `mix hex.audit` は Ash 3.39.1 の LOW 勧告で終了コード1。テストの初回は `idna` の BEAM 書込み先不在。DB のパーティションと deps／build ボリュームを評価用に分離すると全件通過。 |
| world: `.scripts/ci.sh world` と個別実行 | CI **FAIL**／整形・compile・Credo・最終テスト **PASS**：437件、失敗0 | CI は Ash 3.39.1 の LOW 勧告で停止。個別初回は依存モジュール欠損、専用ボリュームでも fixture 不在で3件失敗。正本の `protocol/testdata` を `/protocol/testdata` に読み取り専用でマウントすると全件通過。依存監査と標準 Docker 構成の問題は残る。 |
| assets: `.scripts/ci.sh assets` と同等の個別実行 | 専用ボリュームで監査・整形・compile・Credo・テスト **PASS**：251件、失敗0 | 初回は build／format／compile／Credo 通過後、JOSE の BEAM モジュール不在で起動不可。分離した deps／build で再現せず、アプリのテスト失敗ではない。 |
| shared: `.scripts/ci.sh shared` | **PASS**：34件（18＋9＋7）、失敗0 | `alchemy_auth_client`／`alchemy_client_ip`／`alchemy_rate_limit`。 |
| `.scripts/ci.sh prod-compose`、通常／WAN E2E の `docker compose config -q`、WAN ACL タグゲート | **PASS** | auth／world／assets の prod Compose 構成と loopback publish、E2E 構成、WAN ACL と probe の静的整合のみ。プロセス起動や実通信の確認ではない。 |
| `ci.sh all`、Compose E2E の実行、WAN 実機、Rust fuzz・ベンチ、実 HMD、配布物の実機起動 | **未実行** | 今回は個別コマンドで確認。Compose E2E は構成検査まで、性能と実機は対象外。nightly／`cargo-fuzz`、`cargo-deny` はローカル未導入。 |

テストは Rust のクレート内検証と境界をまたぐ統合、Elixir の HTTP／DB、別ジョブの Compose E2E という層になっている。例えば音声では Rust と OTP が固定ワイヤを共有し、別にループバック実バスと WAN シナリオがある。全リポジトリの行カバレッジ、`unsafe` を含む Windows／OpenXR 実機の網羅率、性能の退行率は今回測っていない。`shared-sim` は crate レベルで `unsafe` を禁止し、外部入力向けの fuzz は protocol／host の CI に置くが、そのジョブの今回通過を主張しない。参照: `client/shared-sim/src/lib.rs:31`、`.github/workflows/protocol-ci.yml:59-77`、`.github/workflows/host-fuzz-ci.yml:21-40`。

## 同種 OSS 比較

| 比較対象 | 同じ軸で見た Alchemy の立ち位置 |
|:---|:---|
| [Godot](https://github.com/godotengine/godot)／[Bevy](https://github.com/bevyengine/bevy) — ランタイムと編集体験 | SoA、LBVH、契約の分離、GPU 補間は小規模の専用ランタイムとして堅実。一方、DCC エディタ、物理・GPU の測定とプラットフォーム別の再現性まで同水準と見る根拠はない。Godot／Bevy の汎用エンジン用途との総合比較ではない。 |
| [Matrix Synapse](https://github.com/element-hq/synapse) — ソーシャル空間の可視性・運用 | 権限が DB の単一変更で収束し、鍵世代で境界を明示する発想は近い。Alchemy はリアルタイムの空間実行と永続門番を分ける。一方、連合・権限運用・監査の継続運転実績は比較不能で、通報証拠の削除失敗は先に直すべき。 |
| [Zenoh](https://github.com/eclipse-zenoh/zenoh) — 配送・運用 | Zenoh に汎用配送を任せ、Alchemy 固有 ACL／AEAD／署名の責任を分けるのは健全。role ACL は動的な部屋権限そのものではなく、本番 ACL 同等性と損失環境の音声品質は未検証。 |
| [Phoenix](https://github.com/phoenixframework/phoenix)／[Ash](https://github.com/ash-project/ash) — サービス境界・品質 | HTTP の pipeline と DB の条件付き更新を使い分け、分離されたテスト入口もある。Ash 自体の勧告に対するロック追随は今回の監査で残件。既存の監査ゲートが検出した点と、固定版の更新が必要な点は別。 |
| [Git](https://git-scm.com/) — アセット履歴 | 内容アドレスと可変 ref の分離は妥当で、署名付き原産地は Alchemy 固有の価値。clone／fetch・共同編集の幅や運用成熟度を Git 並みとは数えない。 |

この比較は設計と保証の範囲の比較であり、比較対象を同一条件で動かしたベンチマークではない。現行は「分散連合型 VR」の足場であり、連合プラットフォームや運用 SLA を既に完成させた評価ではない。

## 優先して確認する次の3件

1. **音声通報の削除再試行** — DB／私有ストアの部分失敗でも、後日追跡可能な削除状態を残す。
2. **オーバーレイ脱スポーンの収束** — Reject 後に正本を再取得し、公開ビュー・Scene Store・物理を揃えるテストを追加する。
3. **品質ゲートの復旧** — Ash 勧告に対応する依存更新のレビューと、Relay Agent の OpenSSL 前提の固定を別々に扱う。監査・署名・期限・テストは緩和しない。
