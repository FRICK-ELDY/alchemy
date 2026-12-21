# Alchemy — 提案詳細（第1評価者 Claude Opus 5.5 / 2026-12-12）

> 評価対象コミット: `main` `460f83b`。提案は加点も減点もしない（`0`）。「継続」は前回からの持ち越し、「新規」は今回の追加。
> 前回の提案のうち、Dual-AST Kernel（目標）と EditCommit への `op_chain_hash` 搭載は実装されたため、strengths に移した。
> 第2評価者（`gpt/`）の文書は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

---

## 技術評価層 — 運営側コア

### world-server

- **Save の破壊防止を `World.Verifier.verify_ripple(room_id, :save, ctx)` 経由にし、既定 Engine に最小規則を置く（新規）** `0`
  > S25 の件数しきい値（weaknesses）を、境界規則が定める拡張点へ移す。OSS 側の既定 Engine は「owner 以外の Save で canonical 実体の despawn 件数に上限」程度に留め、Proprietary の波及ヒューリスティックは別リポジトリの Engine 注入で足す。これで `verify_ripple/3` に初めての本番呼び出し元ができ、フックが机上のものでなくなる。
  > 対象ファイル: `world-server/lib/world/verifier.ex`, `world-server/lib/world/rooms/scene.ex`

- **co-editor の付与・剥奪を world の正本に持ち、host の `co_editor_subs` はそこから引く（新規）** `0`
  > 現在の RBAC は host のセッション表（`session.rs` の `co_editor_subs`）で判定し、world 側の Save は `ensure_scene_writer` で書き手を確かめる。付与の正本を world に置き、Room Token の claim か scene GET で host に渡せば、host 交代で権限が消えたり、改ざんした host が権限を広げたりする余地が減る。
  > 対象ファイル: `client/host-server/src/session.rs`, `world-server/lib/world_web/controllers/room_controller.ex`, `world-server/lib/world/rooms.ex`

- **入口ゲートの `AccessGate` 集約、個人データ運用の文書化、Room 鍵 push 型 epoch ヒント、署名付き HostDelegation・S2S 連合（継続）** `0`
  > 前回提案を持ち越し。いずれも当日コードに未着手。
  > 対象ファイル: `world-server/lib/world/`

### auth-server・assets-server

- **`hex.audit` の新規アドバイザリ（`decimal` / `hpax`）を、到達可能性の評価メモつきで人の承認に回す（新規）** `0`
  > 当日 `decimal 3.2.0`（EEF-CVE-2026-137152）と `hpax 1.1.0`（3 件）で auth / world / assets の `hex.audit` が赤く、`main` の World Server CI は #630 マージ後から失敗のまま（パスフィルタで後続 PR では走っていない）。3 サービスとも `Decimal` を直接使わず、`hpax` は Bandit / Mint の HTTP/2 ヘッダ圧縮経由。過去 3 回の対応（ash / phoenix）と同じ速さで、到達経路の有無を PR 本文に書いて更新するのが望ましい。あわせて、パスフィルタで `main` の赤が放置されないよう、`schedule:` で日次の `hex.audit` / `cargo deny` を走らせるジョブを足す。
  > 対象ファイル: `auth-server/mix.lock`, `world-server/mix.lock`, `assets-server/mix.lock`, `.github/workflows/world-server-ci.yml`

- **読み取り系の緩い rate limit、年齢区分の refresh 時再評価、アドバイザリのトリアージ手順の定型化（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `assets-server/lib/assets_web/`, `auth-server/lib/auth/`

## 技術評価層 — 共通契約層

### protocol/ ・ client/shared-sim

- **SceneStore と Undo の性質テスト（シード固定のランダム op 列で「適用順に依らず収束」「Undo → Redo で元に戻る」「他人の上書き後は Undo が拒否される」）（継続・拡張）** `0`
  > S 系列で op が 12 種に増え、Undo の前提条件も構造操作まで広がったため、例示テストだけでは組み合わせを覆いきれない。`proptest` は新規依存なので人の承認が要るが、既存の決定的 PRNG で op 列を生成するだけでも価値がある。
  > 対象ファイル: `client/shared-sim/src/scene_store/`, `client/client-core/src/undo_stack.rs`

- **Dual-AST の実行予算を「1 tick あたり」だけでなく「部屋全体」でも持ち、超過時に Logic コンポーネントを一時停止して Inspector に表示する（新規）** `0`
  > 現在の上限はコンポーネント単位・tick 単位で、悪意ある（または不注意な）多数の Logic コンポーネントの合計は抑えない。部屋予算と停止理由の可視化は Resonite / VRChat Udon の運用で効いている仕組み。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel.rs`, `client/host-server/src/host_loop.rs`

- **`SceneSnapshot` を `RenderFrame` から分け、専用キー（`…/scene_snapshot`）と `scene_rev` つきキャッシュで配る（新規）** `0`
  > 現在は pose の snapshot と疎 SceneStore が 1 メッセージに同居し、Interest 進入でも全量を取りに行く。Ring 1（永続）と Ring 3（表示）を別チャネルにすれば、weaknesses の構築コストの問題も、`RenderFrame` の責務の膨張も同時に解ける。
  > 対象ファイル: `protocol/proto/render_frame.proto`, `client/host-server/src/main.rs`, `client/app/src/bus/frame/mod.rs`

- **音声チェックポイントの欠落率メトリクス、LBVH の Karras 並列構築、tracking / client_info proto（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `client/shared-sim/src/`, `protocol/proto/`

## 技術評価層 — ホストユーザー端末

### client/app ・ client/host-server

- **計画交代・CrashPromote に world 由来の期待 `op_chain_hash` を渡し、複数の生存候補から選ぶ（新規）** `0`
  > `select_best_crash_scene_candidate` は実装済みでテストもある。world が最後に受理した Save の連鎖ハッシュを期待値にし、生存クライアントから候補を集める経路を結線すれば、S25 の「検疫昇格」が名前どおりになる。
  > 対象ファイル: `client/host-server/src/sim_state.rs`, `client/host-server/src/main.rs`

- **Desktop / XR の surface から「ツール状態」を切り出し、client-core か専用 crate に置く（新規）** `0`
  > Gizmo・Lens・ラジアル・両手操作の状態機械は Desktop と XR でほぼ同じ形をしており、それぞれの surface に結線コードとして散っている。純ロジックの crate に寄せれば、モノリスの解消と wasm32 への移植準備が同時に進む。
  > 対象ファイル: `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/xr/core.rs`, `client/client-core/src/`

- **`operator_prefs` のグローバル状態を注入可能にし、テストを並行安全にする（新規）** `0`
  > 「remember-me を消した回数」の epoch は、soft refresh と sign-out の競合を検知するための正当な仕組みなので残す。ただし保持場所をプロセス全域から prefs ハンドルへ移せば、テストの並行性と本番の複数アカウント切替の両方が楽になる。
  > 対象ファイル: `client/app/src/operator_prefs.rs`

- **`allow_p2p` の判定表の固定、システム UI 非偽装の保証表、make-before-break 交代、AEC / ML ノイズ抑制、`interp.wgsl` 実ディスパッチ、Windows 配布物のコード署名と自動更新、Permissions UI と参加者一覧からの kick（継続）** `0`
  > 前回提案を持ち越し。Room の kick UI は今も「対象 sub を手入力」のまま（`system_ui/dash/room.rs` L284）。co-editor RBAC が入ったので、参加者一覧から「共同編集者にする / 外す / kick」を出すと権限の実装が UI に届く。
  > 対象ファイル: `client/app/src/system_ui/dash/room.rs`, `client/app/src/`

## 技術評価層 — 転送・公開エッジ

### relay-server / relay-agent / edge

- **mTLS 証明書の部屋束縛、マルチテナント名前空間・CCU / 帯域 QoS（継続・目標）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `relay-server/`, `relay-agent/`

## Optional Profile

### market-server / BillingProvider

- **BillingProvider / market-server（目標・BSL-1.1）（継続）** `0`
  > ディレクトリ未設置のため評価対象外。新設時は直下に BSL-1.1 `LICENSE` を置く。
  > 対象ファイル: なし

## 横断評価

### テスト戦略・DX

- **ローカル CI と GitHub Actions の結果が割れたら気づける仕組み（新規・前回提案の具体化）** `0`
  > 当日、Windows ローカルでは `operator_prefs` の 6 件が落ち、Ubuntu の Actions は緑だった。`windows-release.yml` があるので、`cargo test -p client` だけを Windows ランナーで週次に回すと、OS 依存の並行性の差を早く拾える。
  > 対象ファイル: `.github/workflows/rust-ci.yml`, `.github/workflows/windows-release.yml`

- **巨大ファイルと `allow(dead_code)` の件数を CI で出力する（新規）** `0`
  > ゲートにはせず、PR のログに「本番コード 2,000 行超のファイル」と「`allow(dead_code)` 件数（前回比）」を出すだけでよい。負債の増加が数字で見えると、S27 のような「解体」スライスの効果を測れる。
  > 対象ファイル: `.scripts/ci.sh`, `.github/workflows/rust-ci.yml`

- **ステップ時間と失敗理由の記録、packed revision / overlay CAS の性質テスト（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `.scripts/ci.sh`

### プロジェクト全体設計

- **PR テンプレートに「`architecture/` の更新、または不要の理由」欄を置き、`code-review.mdc` の確認項目にする（新規）** `0`
  > 規則（`roadmap/README.md` L45）は既にあるが、守られたかを PR 上で確かめる手段が無かった。テンプレートとレビュー観点に入れれば、28 スライス分のずれは起きにくい。まずは `trust-boundary.md` に「編集 op × 発行者 × 検証箇所 × 失敗時の挙動」の表を足すところから始める。
  > 対象ファイル: `.github/pull_request_template.md`（新設）, `.cursor/rules/code-review.mdc`, `.workspace/0_doc/architecture/trust-boundary.md`

- **未成年保護の 4 層（auth・world・relay・client）を 1 枚の保証表にまとめる（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`
