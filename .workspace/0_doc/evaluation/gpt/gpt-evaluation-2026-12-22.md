# Alchemy — 第2評価者（第2系統）の総合評価（2026-12-22）

> **実行モデルに関する注記**: `evaluation.mdc` は第2評価者に GPT-6.2 Sol を指定しているが、利用可能なモデル一覧に該当モデルが無かったため、代替として `grok-4.7-high` で実行した。第2評価者の独立性（`opus/` 非参照）は維持している。

- **対象:** `main` `5054ae31`（#937）。前回 `460f83b` から **367 コミット**、PR #635〜#937。評価対象の作業ツリーは当該コミット。評価文書のアーカイブ移動は未コミットだが、コード・CI・構成の採点対象ではない。`#938` 以降の main 進行は見ていない。
- **独立性:** 前回の自系統と前回のまとめのみ参照。`evaluation/opus/` のファイルは未読。当日の採点はソースと検証結果から独立に行った。
- **詳細:** [強み](gpt-specific-strengths-2026-12-22.md) · [弱み](gpt-specific-weaknesses-2026-12-22.md) · [提案（0点）](gpt-specific-proposals-2026-12-22.md)

## 総評

**+154 / -7 = 147点**。前回（2026-12-12、第2評価者）の **+117 / -10 = 107点** から **+40点**。加点は +37、減点の絶対値は 3 減った。前回まとめの P0 / P1 / P2 は、PIN 互換、Save 権限、snapshot キャッシュ、CI 緑化、handover 検疫、Dash 境界、Hierarchy 結線、部分失敗追跡まで、コード上で閉じたことを再読で確認した。この 10 日で Formula カーネル、FlatBuffers FrameDelta、AVBD、Web Guest / wt-gateway、500 行分割、Dev Tool MVP まで本番経路に入った。一方、**配信周期を 60Hz と書く正本と、実際の 30Hz publish** が残る。Formula Ring 1 の ACL 外書込と、保証表の XPBD / protobuf / ワイヤー可視化の遅れも残る。

点数は上限のない項目積み上げ。前回と同じ第2評価者・基準で比較したが、追加実装・追加指摘を含むため進捗率や完成度のパーセンテージには換算しない。

## ブロック別スコア

| ブロック | 加点 | 減点 | 正味 | 評価した主な境界 |
|:---|---:|---:|---:|:---|
| 運営側コア — auth-server | +11 | 0 | 11 | ID 正本・RS256／JWKS・ToS・outbox |
| 運営側コア — assets-server | +12 | 0 | 12 | CAS／Quota、読取認可、VCS、I/O 503 |
| 運営側コア — world-server | +19 | 0 | 19 | 入室・lease・権限 Save・音声墓標・WT ticket |
| 共通契約 — protocol | +16 | -2 | 14 | PIN 互換・FlatBuffers 外側署名。配信周期の正本ずれ |
| 共通契約 — shared-sim | +22 | 0 | 22 | COW／SoA／Formula／AVBD／役割レジストリ |
| ホスト端末 — host-server | +16 | -1 | 15 | 60／30Hz・編集ゲート・handover・snapshot。Ring 1 ACL 外 |
| ホスト端末 — client/app・client-core・web-guest・HostSupervisor | +28 | -1 | 27 | 補間・Lens・Formula 描画・Web Guest。Dev Tool の XR 未結線 |
| 転送・公開エッジ — relay-server／relay-agent／wt-gateway／edge | +15 | 0 | 15 | role ACL・WT allocate・1-RTT Gateway・Tunnel |
| 横断評価 — テスト／運用／配布／設計 | +15 | -3 | 12 | CI の層・監査緑・500 行分割。保証表残件・dead_code・Auto update 赤 |
| **合計** | **+154** | **-7** | **147** | **+154 / -7 = 147点** |

- `launcher/` は廃止済み。起動は `client/app/src/host_supervisor/`。Optional Profile の `market-server/`／BillingProvider、Proprietary 検疫、Frame Spot-Check は減点しない。Common Tools（s-933〜s-936）は評価対象コミットでは計画のみ。Wake-on-Join、完全自動移譲、20／60Hz 配信選択、本番連合の未実装部分も対象外。
- 技術／横断の読み合わせには [目標構成](../../architecture/overview.md)、[現行コード地図](../../architecture/current/README.md)、[信頼境界](../../architecture/trust-boundary.md)、[Vision](../../../vision.md) を用いた。

## 12月12日以降の実装確認

| スライス | 実経路で確認したこと | 数えない保証 |
|:---|:---|:---|
| P0-1 | PIN を `0.30.0-s899` へ上げ、前ピン拒否と golden 検証を protocol CI に置いた。`protocol/src/frame_tick.rs:26-36`、`protocol/tests/render_frame_pin_compat.rs` | 異版セッションの実結合試験 |
| P0-2 | `trust-boundary.md` に編集 op 表、Save の `verify_ripple`、PR テンプレの architecture 欄。後続の Formula / WT / Cone / Dev Tool も `current/` に載る | 保証表の全行が後続スライスへ追随済み、という意味ではない（W2 残件） |
| P1-1 | snapshot の tip キャッシュ、COW ロック外再構築、soft トークンバケット。`client/host-server/src/snapshot_query.rs`、`queryables.rs:153-244` | `session_pub` の所持証明 |
| P1-2 | Save 破壊拒否を権限化し `verify_ripple(:save)` 経由。`world-server/lib/world/rooms/scene/save.ex:188-201` | Save 以外の `verify_ripple` 結線 |
| P1-3 | epoch 注入化。`decimal 3.2.1` / `hpax 1.1.1`。3 サービス `mix hex.audit` 勧告ゼロ。日次監査ジョブ | Windows 全件 `cargo test` の再実行（今回未実施） |
| P1-4 | 期待ハッシュ欠落・不一致・snapshot 欠落を fail-closed。CrashPromote 候補選択を結線。`sim_state/handover.rs:273-358` | HostSupervisor の env 注入、生存ピア複数収集 |
| P2-1〜P2-4 | Dash 型分離、Hierarchy 検索 UI、Sheet×SimPatch 表、PUT 前墓標、OverlayResyncTracker | EntityId のクライアント採番（host 割当のまま） |
| s-790 / s-799 | 既定剛体ソルバーを AVBD へ。摩擦・双対・箱の面クリップ。`sim/mod.rs:208` | 辺-辺厳密解、極端質量比 |
| s-897 / s-899 | FlatBuffers FrameDelta と PIN バンプ。client は `verify_and_decode_frame_delta_with_key`。配信はなお 30Hz | 60Hz 配信、旧 Protobuf デルタとの同時運用 |
| s-909〜s-914 | Formula IR / 2 レーン kernel / DSL / Dual Editor / 空間結線。host `step_split_with_grabbed` | 接触・視線トリガー、汎用 VM |
| x0155〜x0169 / s-692 | wt-gateway、WT ticket、案 A′ allocate、Web Guest 狭い入室、Compose スモーク | 公開 Wasm 配布、ブラウザ CI、長時間 Host 交代 |
| s-926 / s-701 / s-720 | ConeMesh / ConeCollider、Desktop Dev Tool、New Entity の Dev Tool 移管 | XR Dev Tool、Common Tools 本体（対象コミットでは未実装） |
| s-830〜s-847 | 本番ファイルの 500 行分割、テスト外出し | テストファイル自体の 500 行 |

## 前回からの解決確認

[前回の自系統弱み](archive/2026-12-12/gpt-specific-weaknesses-2026-12-12.md) と [前回まとめの採用弱み](../archive/2026-12-12/specific-weaknesses-2026-12-12.md) を突き合わせた。`closed` は以前の具体的な欠陥が塞がった意味であり、関連するすべての障害が解消した意味ではない。

### まとめ W1〜W13

| ID・前回弱み | 由来 | 判定 | 現行点・直接確認した根拠 |
|:---|:---|:---|:---|
| W1 S24 Frame 署名と PIN 不一致 | まとめ -3 / GPT -3 | **closed** | 0。PIN 更新、前ピン拒否、overrides 除去で検証失敗。`protocol/src/frame_tick.rs:20-36`、`protocol/tests/render_frame_pin_compat.rs:45-101` |
| W2 architecture 未更新 | まとめ -3 | **partial** | **-1**（当日の保証表残ドリフト）。S1〜S28 と編集 op 表は入った。残件は 60Hz 表記、XPBD／protobuf、ワイヤー可視化の非保証遅れ |
| W3 Save 件数しきい値 | まとめ -2 | **closed** | 0。権限ベース、owner 全削除可、非 owner は 1 件でも拒否。`save.ex:188-201`、`default_ripple_engine.ex:19-40` |
| W4 snapshot 無キャッシュ | まとめ -2 | **closed** | 0。tip キャッシュ、ロック外 COW、soft レート。`snapshot_query.rs:1-14`、`queryables.rs:184-244` |
| W5 肥大ファイルと Dash 境界 | まとめ -2 | **closed** | 0。本番 `.rs`/`.ex` に 500 行超なし。`DashState` は `ConnectionEdit` / `RoomSession` を分離。`model.rs:262-289` |
| W6 hex.audit 赤 | まとめ -1 / GPT -2 | **closed** | 0。3 サービスとも評価日に勧告ゼロ。日次ジョブあり。`daily-deps-audit.yml` |
| W7 handover の hash 未照合 | まとめ -1 | **closed** | 0。env 受信、tip 進行時必須、候補選択結線、Planned の snapshot 欠落は起動停止。注入未配線は保証表の非保証 |
| W8 operator_prefs の Windows 競合 | まとめ -1 | **closed** | 0。テスト時 epoch を thread-local 注入。`vault_sync.rs:40-53`。Windows 全件再実行は未実施 |
| W9 Sheet / SimPatch 並走 | まとめ -1 / GPT -1 | **closed** | 0。実行順と「SimPatch 勝ち」を `sim/epoch/mod.rs:5-20` とテストで固定。`live_edit/mod.rs` 文書も更新 |
| W10 allow(dead_code) 倍増 | まとめ -1 | **partial** | **-1**。120 → 109。本番抑制が残る |
| W11 Hierarchy / EntityId 未配線 | まとめ -1 / GPT -1 | **closed** | 0。検索 UI は Desktop キーボードと extract に結線。EntityId は host 採番を P2-2 スコープとして文書化。`extract/mod.rs:18`、`spatial_lens_actions.rs:148-165` |
| W12 通報の DB 同時喪失 | まとめ -1 / GPT -1 | **closed** | 0。PUT 前 `put_pending`、失敗時は PUT 拒否。`intake.ex:198-218` |
| W13 overlay 打切り後の追跡 | まとめ -1 / GPT -1 | **closed** | 0。`OverlayResyncTracker` が未収束 id を保持し後続 install で解消。`overlay_resync.rs:7-50` |

### 自系統のみ（前回 GPT 7 件）

| ID | 判定 | 根拠 |
|:---|:---|:---|
| W2 通報 DB | **closed** | 上記 W12 |
| N1 PIN | **closed** | 上記 W1 |
| W7 SimPatch | **closed** | 上記 W9 |
| W11 despawn | **closed** | 上記 W13 |
| W6 Dash | **closed** | 上記 W5 |
| N2 Hierarchy / 採番 | **closed** | 上記 W11 |
| N3 hex.audit | **closed** | 上記 W6 |

- **まとめ 13 件:** closed 11 / partial 2 / open 0 / superseded 0。
- **自系統 7 件:** closed 7 / partial 0 / open 0 / superseded 0。
- **基準回帰 B:** `460f83b..5054ae31` で `evaluation.mdc` の採点基準・観点に差分なし。該当なし。

## 検証と限界

| 確認対象 | 結果と範囲 |
|:---|:---|
| `protocol`: `cargo test --locked --quiet` | **PASS**。ユニット 226 件ほか、失敗 0。前回 188 件から増加。 |
| `relay-agent`: `cargo test --locked --quiet` | **PASS**、55 件、失敗 0。前回 46 件。 |
| `auth` / `assets` / `world`: `mix hex.audit` | **PASS**、3 サービスとも勧告なし。 |
| GitHub Actions（`main`） | `#932` の Rust CI・E2E・Docs は **PASS**。`#929` では Protocol / World / Assets / Host fuzz / WT Compose も **PASS**。`5054ae31` は docs コミットで、製品ジョブは path filter により走っていない。**Auto update PR branches は `UPDATE_BRANCH_TOKEN` 未設定で毎回 FAIL**（N4）。評価中に `#938` が走り始めたが対象外。 |
| Rust client 全体 / Windows 全件 | ローカルの workspace 全テストは重いため未実施。`#932` の Ubuntu Rust CI 成功を参照。 |
| Fuzz／性能／実機 | protocol CI に pin 互換と fuzz ジョブがある。ローカル fuzz、全体カバレッジ、異版ライブ結合、実機 XR／HMD、長時間負荷、Windows 配布物の実機起動は行っていない。 |

ライセンス上の Verifier 非保証、SSoT 分離、Secret を跨がせないプロセス管理は維持されている。`wt-gateway` は Apache-2.0。Formula と Web Guest は実装範囲を保証表が切り分けているが、配信周期の数字だけは正本が先行している。

## 同種プロジェクトとの比較

- [Bevy](https://github.com/bevyengine/bevy)／[Godot](https://github.com/godotengine/godot)：SoA・役割コンポーネント・AVBD・Formula グラフは専用エンジンとして平均を上回る。汎用編集の完成度や実機ベンチではまだ並ばない。
- [Resonite](https://resonite.com/)：コンポーネント Slot、Inspector、Dev Tool、ProtoFlux 相当の Formula に寄せている。XR パリティとツールセットは MVP 段階。
- [Zenoh](https://github.com/eclipse-zenoh/zenoh)：配送を汎用品に任せ、その上で役割 CN・部屋の鍵・署名を分ける設計は健全。Web は Gateway が第1壁を代行し、部屋権威と拠点 CA を分けている。
- [Phoenix](https://github.com/phoenixframework/phoenix)／[Ash](https://github.com/ash-project/ash)：HTTP 門番と DB 条件付き更新は堅い。依存監査は今回緑。
- [Git](https://git-scm.com/)／[Matrix](https://spec.matrix.org/)：内容アドレスと可変 ref、状態の受理・配送の分離に共通点がある。連合・運用年数は同等と数えない。

## 次に優先する3件

1. **Frame 周期の正本をコードに合わせる** — 保証表・protocol 文書の「60Hz 配信」を 30Hz に直すか、本当に 60Hz publish へ上げる。
2. **Formula / Logic Ring 1 を編集 ACL に載せる** — ロック・SoftLease・サブツリーをグラフ書込にも適用するか、許可帯を明示する。
3. **保証表の残ドリフトと Auto update トークン** — `client.md` の XPBD／protobuf、overview のワイヤー可視化、`UPDATE_BRANCH_TOKEN` の運用を閉じる。
