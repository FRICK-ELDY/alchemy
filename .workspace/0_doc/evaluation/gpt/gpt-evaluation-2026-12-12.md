# Alchemy — 第2評価者 GPT-6.2 Sol の総合評価（2026-12-12）

- **対象:** `460f83b`。前回記載の main `5194ee1` から 242 コミット。評価対象のコード・CI・構成に未コミット差分なし。S28 の main マージ `189ba58` 以降の差分はロードマップのメモ2本のみ。
- **独立性:** 前回の自系統と前回のまとめのみ参照。`evaluation/opus/` のファイルは未読。当日の採点はソースと検証結果から独立に行った。
- **詳細:** [強み](gpt-specific-strengths-2026-12-12.md) · [弱み](gpt-specific-weaknesses-2026-12-12.md) · [提案（0点）](gpt-specific-proposals-2026-12-12.md)

## 総評

**+117 / -10 = 107点**。前回（2026-12-07、第2評価者）の **+96 / -13 = 83点** から **+24点**。加点は +21、減点の絶対値は 3 減った。共同編集の Scene Store／描画／純ロジック分離が実装として前進し、前回の CAS・Docker fixture・遠隔平文既定・OpenSSL 要件を閉じた。一方、**新旧版で同じ PIN なのに署名済み Frame のバイト列が異なる**点は、同じ版だけで緑になる E2E では見えない。依存監査も旧 Ash は解消したが、別の固定依存が3サービスを止めている。

点数は上限のない項目積み上げ。前回と同じ第2評価者・基準で比較したが、追加実装・追加指摘を含むため進捗率や完成度のパーセンテージには換算しない。

## ブロック別スコア

| ブロック | 加点 | 減点 | 正味 | 評価した主な境界 |
|:---|---:|---:|---:|:---|
| 運営側コア — auth-server | +11 | 0 | 11 | ID 正本・RS256／JWKS・ToS・outbox |
| 運営側コア — assets-server | +12 | 0 | 12 | CAS／Quota、読取認可、VCS、I/O 503 |
| 運営側コア — world-server | +17 | -1 | 16 | 入室・lease・永続 Save・音声監査。削除義務の DB 同時障害が残る |
| 共通契約 — protocol | +10 | -3 | 7 | 型別ワイヤ・デコード・音声ベクタ。異版署名が PIN で区別されない |
| 共通契約 — shared-sim | +14 | -1 | 13 | COW／SoA／ID・Dual-AST・差分。複数投影が残る |
| ホスト端末 — host-server | +12 | -1 | 11 | 60／30Hz・入室／編集ゲート・引継ぎ。脱スポーンの打切り後が弱い |
| ホスト端末 — client/app・client-core・HostSupervisor | +19 | -2 | 17 | 補間・GPU・XR・音声・純ロジック。Dash と S28 配線に残件 |
| 転送・公開エッジ — relay-server／relay-agent／edge | +9 | 0 | 9 | role ACL・独立証明書発行・Tunnel |
| 横断評価 — テスト／運用／配布／設計 | +13 | -2 | 11 | CI の層・観測・配布・現行地図。現行の固定依存監査が失敗 |
| **合計** | **+117** | **-10** | **107** | **+117 / -10 = 107点** |

- `launcher/` は廃止済みで、追跡ファイルなし。起動・退出の実装は `client/app/src/host_supervisor.rs` のみ採点。Optional Profile の `market-server/`／BillingProvider、Proprietary 検疫、現行の方針から外れた Frame Spot-Check は減点しない。Wake-on-Join、完全自動移譲、20／30／60Hz 選択、本番連合、Web／Quest クライアントの未実装部分も対象外。
- 技術／横断の読み合わせには [目標構成](../../architecture/overview.md)、[現行コード地図](../../architecture/current/README.md)、[信頼境界](../../architecture/trust-boundary.md)、[Vision](../../../vision.md) を用いた。区別を保つため、relay の CN 境界を動的な部屋 ACL とせず、world の検証は永続操作の境界とした。配布 ZIP は実装済みだが、その導入実績や署名済みインストーラーは評価しない。

## 12月7日以降の実装確認

| スライス | 実経路で確認したこと | 数えない保証 |
|:---|:---|:---|
| S1〜S16（前段） | Scene Store mirror、構造操作・コンポーネントのワイヤ、署名付き RoomSnapshot／EditCommit catch-up、揮発 scrub と確定編集の区別。`protocol/proto/edit.proto`、`client/app/src/bus/edit.rs`、`client/host-server/src/edit.rs` | すべての編集操作が異版／移譲過程で同等、という保証 |
| S17 | COW の shard 共有、kind index、DisplayFrame 列再利用。`client/shared-sim/src/scene_store/cow_tables.rs:130-185,430-474`、`client/app/src/epoch_view.rs:298-414` | すべての書込・描画が無割当、という意味ではない |
| S18 | per-entity Material の GPU 更新、PBS／Toon の分離と世代スキップ。`client/app/src/material.rs`、`client/app/src/scene/gpu.rs:833-867` | GPU／HMD 別の負荷測定 |
| S19 | ComponentId の名前空間付き採番に本番呼び出しがある。`client/shared-sim/src/ids.rs:89-102`、`client/app/src/spatial_lens/extract/mod.rs:473-485,1234-1266` | full actor ID の異なる任意の2人で絶対非衝突、という保証 |
| S20 | Dual-AST の出力型を Ring 1／2 に分離し、引継ぎ bundle の検疫・適用を独立させた。`client/shared-sim/src/dual_ast/kernel.rs:241-370`、`client/host-server/src/sim_state.rs:531-579` | 汎用実行器・ライブ計算証明 |
| S21 | `client-core` と `shared-sim` の wasm32 リリースビルドを CI に置く。`.github/workflows/rust-ci.yml:172-192` | Web 版の稼働 |
| S22 | host が区画祖先と担当 sub を評価し、バッチもチェック。CJK ラベル用の描画面を用意。`client/host-server/src/edit.rs:481-580`、`client/app/src/spatial_lens/extract/mod.rs:3255-3290` | world が全ライブ ACL を再実行する保証 |
| S23 | 動的 Uniform 槽を導入し、描画から `shared.world` をロックする箇所を除いた。`client/app/src/scene/gpu.rs:876-920,1438-1612` | `soft_lease_hints` 等を含む全面的な lock-free |
| S24 | Desktop／XR の Tier2、Undo 対象、署名付き bundle と `visual_overrides` の配信・消費が本番経路に入った。`client/app/src/spatial_lens/controller.rs:381-468`、`client/host-server/src/host_loop.rs:454-552`、`client/app/src/bus/frame/mod.rs:217-231,317-319` | 未更新の署名 PIN で新旧版が相互運用できる保証（N1） |
| S25 | world は条件つきで全消去を拒否。CrashPromote の取得済み snapshot は検疫して Scene Store に昇格する。`world-server/lib/world/rooms/scene.ex:336-386`、`client/host-server/src/main.rs:1384-1412,1475-1493` | 生存クライアントからの複数候補収集、既知の op-chain との常時照合。実経路は旧ホスト照会・候補1件・`None` を渡す |
| S26 | `WireToLocal` に有界な dense／専用帯／高 ID の疎格納。稼働中の差分は host の `entity_rows` で remap して適用。`client/shared-sim/src/ids.rs:179-224`、`client/host-server/src/sim/epoch.rs:698-794,1334-1350` | 永続 ID 移行済み、Sheet／Arena の二重投影解消 |
| S27 | Scene の GPU 部分／テストを分割し、Material／照明・Pending Edit・Undo を `client-core` へ移した。`client/app/src/scene/{mod,gpu,tests}.rs`、`client/client-core/src/lib.rs:13-34` | プロセス境界や Dash の状態機械まで分割完了 |
| S28 | Dual-AST 算術／汎用書込の核は稼働中のカーネルへ追加。Hierarchy フィルタと EntityId 採番は API・単体テストあり、本番入口は従来経路（N2）。`client/shared-sim/src/dual_ast/kernel.rs`、`client/shared-sim/src/ids.rs:113-134`、`client/app/src/spatial_lens/extract/mod.rs:397-429` | 根拠のない「全ピア非衝突」や検索 UI の出荷 |

## 前回からの解決確認

[前回の自系統弱み](archive/2026-12-07/gpt-specific-weaknesses-2026-12-07.md) と [前回まとめの採用弱み](../archive/2026-12-07/specific-weaknesses-2026-12-07.md) を突き合わせた。重複9件は一度だけ判定。`closed` は以前の具体的な欠陥が塞がった意味であり、関連するすべての障害が解消した意味ではない。

| ID・前回弱み | 由来 | 判定 | 現行点・直接確認した根拠 |
|:---|:---|:---|:---|
| W1 Custom の遠隔平文既定 | まとめのみ -2 | **closed** | 0。遠隔の裸ホストは HTTPS／TLS、明示的な平文は Connect／Apply の確認。ループバック・LAN の選択は維持。`client/app/src/operator_prefs.rs:277-371`、`client/app/src/system_ui/connection.rs:45,129` |
| W2 通報証拠の孤立 | 両方 -2 | **partial** | **-1**。ClipStore の失敗は墓標を書き直して purge。残件は行がない時点で DB まで失うとログしかないこと。`world-server/lib/world/moderation/voice_reports.ex:262-350,517-570` |
| W3 OpenSSL の対応条件不足 | 両方 -2 | **closed** | 0。3.4+ を明示して `run()` が起動時に弾く。期限と CN は維持され、ローカル現行テストも46件成功。`relay-agent/src/lib.rs:274-316,559-625,905-933`、`relay-agent/README.md:27-42` |
| W4 Ash 固定版の旧監査失敗 | GPT -2／まとめ -1 | **closed** | 0。auth／world は Ash 3.40.1 に更新され、旧勧告は再実行で非検出。監査自体は N3（別の依存、-2）で引き続き赤。`auth-server/mix.lock:3`、`world-server/mix.lock:2` |
| W5 world ローカル CI の fixture 欠落 | 両方 -1 | **closed** | 0。Compose が読み取り専用で供給し、CI が明示パスを設定。解決失敗は skip せず明示エラー。構成を確認したが Docker 内テスト全体は未実行。`world-server/docker-compose.yml:32-38`、`.scripts/ci.sh:139-144`、`world-server/test/support/protocol_testdata.ex:10-52` |
| W6 UI 状態集中 | 両方 -1 | **partial** | **-1**。System UI は責務別に抽出。残件は Dash が資格情報・接続編集・入室状態を同じ可変境界に置くこと。`client/app/src/system_ui/mod.rs:25-45,327-337`、`client/app/src/system_ui/dash/state.rs:273-388` |
| W7 4 系統の状態並走 | 両方 -1 | **partial** | **-1**。S26 で差分経路を追加。残件は Sheet からの同期と複数の公開投影が残り、remap の適用結果も共有契約で扱われないこと。`client/host-server/src/host_loop.rs:1170-1183`、`client/host-server/src/sim/epoch.rs:698-794,1322-1395` |
| W8 現行コード地図に音声帯なし | まとめのみ -1 | **closed** | 0。音声クレート、world の検証・墓標、ワイヤ・入口、経路図を追加し、実際の分割と突き合わせた。`.workspace/0_doc/architecture/current/06_world_server.md:137-189`、`current/07_protocol.md:100-111`、`current/09_client_workspace.md:96-106`、`client/voice-bus/src/lib.rs`、`world-server/lib/world/moderation/voice_reports.ex:262-275` |
| W9 保証表が実装済み機能を除外 | 両方 -1 | **closed** | 0。client の補間／Voice 通報・WAN と assets の Commit／Cert の現行範囲を明記。非保証は実機・運用等へ限定。`.workspace/0_doc/architecture/client.md:33-37`、`assets-server.md:26,42`、`client/app/src/epoch_view.rs:319-374`、`client/app/src/system_ui/dash/report.rs`、`assets-server/lib/assets/vcs/cert.ex` |
| W10 CAS の欠損と I/O 障害を混同 | 両方 -1 | **closed** | 0。認可を先に行い、404／503 を分け、障害専用カウンタを増やす。`assets-server/lib/assets/blobs.ex:510-575`、`assets-server/lib/assets_web/controllers/blob_controller.ex:64-70` |
| W11 脱スポーンの正本との未収束 | GPT -2／まとめ -1 | **partial** | **-1**。再 GET・世代比較から再投影する。残件は打切り後に自ら未収束を解消できず後続 install を待つこと。`client/host-server/src/inventory_despawn.rs:441-481,520-620,654-705`、`client/host-server/src/host_loop.rs:1531-1578,2035-2186` |
| W12 音声ビルドツールの前提不足 | まとめのみ -1 | **closed** | 0。C／CMake／ALSA の要件を README と WSL セットアップに明記。実際に CI でもインストールし、`opus` と ALSA バックエンドを含めてビルドする。`README.md:34-79`、`.scripts/wsl-setup.sh:8-12`、`.github/workflows/rust-ci.yml:44-47` |

- **重複を除く12件:** closed 8／partial 4／open 0／superseded 0。
- **自系統9件のみ:** closed 5／partial 4／open 0／superseded 0。
- **基準回帰 B:** 採点・判定・今回の依頼における基準の変更なし。`5194ee1..460f83b` の評価ルール差分は前回文書でも適用済みの第2評価者名だけで、同じ欠陥に別基準を当てる作業は該当しない。

## 検証と限界

| 確認対象 | 結果と範囲 |
|:---|:---|
| `protocol`: `cargo test --locked --quiet` | **PASS**、188件（169＋1＋18）、失敗0。 |
| `relay-agent`: `cargo test --locked --quiet` | **PASS**、46件、失敗0。端末の既定 `PATH` には `openssl` がなかったが、テストは対応版探索込みで成功。実運用の VPS は未確認。 |
| `auth-server`／`assets-server`／`world-server`: `mix hex.audit` | **FAIL**、各終了コード1。`decimal`／`hpax` の同一4勧告。旧 Ash 勧告は出ていない。[world の main CI](https://github.com/FRICK-ELDY/alchemy/actions/runs/48880099498) も同じ理由で失敗。日付によって監査データが変わるため、先の green と両立する。 |
| world の Docker Compose | `docker compose … config -q` **PASS**。fixture の mount と CI の明示パスを直接照合。ローカル Docker での全テスト通過は未確認。 |
| Rust client 全体／Compose | ローカルのワークスペース整形＋全テストは実行が許可されず未実施。ソースが同じ main `189ba58` の [Rust CI](https://github.com/FRICK-ELDY/alchemy/actions/runs/48900870872) と [Hermetic／WAN Compose](https://github.com/FRICK-ELDY/alchemy/actions/runs/48900870857) が **PASS**。wasm32 はコンパイル確認。 |
| Fuzz／性能／実機 | [S26 の host fuzz](https://github.com/FRICK-ELDY/alchemy/actions/runs/48882036317) と [S24 の protocol CI](https://github.com/FRICK-ELDY/alchemy/actions/runs/48815851475) の成功を参照。ローカルの fuzz、全体カバレッジの測定、異版試験、unsafe の Miri、実機 XR／IME、長時間負荷、Windows 配布物の実機起動は行っていない。`ci.sh all` の通過は主張しない。 |

テストはクレート内、サービス HTTP／DB、共通 fixture、Compose E2E の層に分かれる。音声負荷は記録ジョブであり、物理・GPU の性能回帰ゲートが整ったとは言えない。ライセンス上の Verifier 非保証、SSoT 分離、Secret を跨がせないプロセス管理は維持されている。Rust の抽出は効果が大きいが、状態投影の更新順・TODO の負債管理は、個別の再現テストと履歴に依存する部分が残る。

## 同種プロジェクトとの比較

- [Bevy](https://github.com/bevyengine/bevy)／[Godot](https://github.com/godotengine/godot)：SoA・描画抽出・純ロジックの分離は専用エンジンとして筋が良い。COW や GPU 槽拡張について同条件のベンチはなく、成熟した汎用編集・デバッグ環境に達したとは言えない。
- [Zenoh](https://github.com/eclipse-zenoh/zenoh)：配送を汎用品に任せ、その上で役割 CN・部屋の鍵・署名を分ける設計は健全。アプリ側の署名世代管理は Zenoh が代替しない。
- [Phoenix](https://github.com/phoenixframework/phoenix)／[Ash](https://github.com/ash-project/ash)：HTTP の入口と DB の条件付き更新の使い分けは堅い。依存監査が正常に落ちることと、固定版の状態が健全なことは別。
- [Git](https://git-scm.com/)／[Matrix](https://spec.matrix.org/)：内容アドレスと可変 ref、状態の受理・配送の分離には共通点がある。Alchemy の署名付き出所・空間実行は固有の価値だが、連合・移行・運用年数を同等と数えない。

## 次に優先する3件

1. **署名と世代の一貫性** — 異版を入室時に識別できるようにし、Frame の版組み合わせを検証する。署名は緩めない。
2. **3サービスの依存監査** — 担当者が影響範囲と互換性を確認し、`decimal`／`hpax` 対応後の audit・テストを揃える。
3. **部分失敗後の追跡** — 通報での DB／ClipStore 同時障害と、オーバーレイ脱スポーン再同期の打切りを、次回の正常動作だけに依存しない回復経路へつなぐ。
