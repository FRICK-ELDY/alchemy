# Alchemy — 提案詳細（第1評価者 Claude Opus 5.5 / 2026-12-22）

> 評価対象コミット: `main` `5054ae31`。提案は加点も減点もしない（`0`）。「継続」は前回からの持ち越し、「新規」は今回の追加。
> 前回の提案のうち、`verify_ripple` 経由の Save 破壊防止、`hex.audit` の更新と日次監査、PR テンプレートの `architecture/` 欄、`operator_prefs` の注入化、計画交代・CrashPromote の候補選択の結線、`SceneSnapshot` と 60Hz Frame の分離（s-898）は実装されたため、weaknesses の再判定または strengths に移した。
> 第2評価者（`gpt/`）の文書は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

---

## 技術評価層 — 運営側コア

### world-server

- **`ALCHEMY_EXPECTED_OP_CHAIN_HASH` と `ALCHEMY_PREV_HOST_PUB` を world（最後に受理した Save）から HostSupervisor 経由で注入する（新規・W7 の残件）** `0`
  > host 側は期待値が無ければ fail-closed で起動を止めるところまで入った（`boot_resume.rs` L296-356）。ところが client/app にも world にもこの 2 つの環境変数を作るコードが無く、本番の交代では「期待値なし」に当たる。world が `Save` 受理時に記録している連鎖ハッシュを handover / promote の API 応答に載せ、HostSupervisor が子プロセスの環境に渡せば、S25 の検疫昇格が端から端までつながる。
  > 対象ファイル: `world-server/lib/world/rooms/`, `client/app/src/host_supervisor/`, `client/host-server/src/boot_resume.rs`

- **co-editor の付与・剥奪を world の正本に持ち、host の `co_editor_subs` はそこから引く（継続）** `0`
  > `trust-boundary.md` L120 のとおり、本番の world は `editor` role を配らない。正本を world に置いてから付与 UI を出すこと。その前に、weaknesses の Formula 経由の迂回を塞ぐ必要がある（付与と同時に顕在化するため）。
  > 対象ファイル: `world-server/lib/world/rooms/`, `client/host-server/src/session/`

- **GatewayNotify（kick / revoke 通知）を durable outbox にする（新規）** `0`
  > 現在の `World.GatewayNotify`（`gateway_notify.ex` L1-30）は 750ms の best-effort 送信で、失敗しても kick は 200 を返す（durable outbox は非保証と明記）。ticket の寿命が短いので窓は限られるが、auth の relation outbox と同じ形（DB 行 + 再送ワーカー）にすれば、kick したゲストが Gateway 側で生き残る窓を閉じられる。あわせて、Gateway 用トークンが未設定のとき `:auth_internal_token` へ落ちる経路は、prod では起動時に拒否するほうが漏洩時の影響範囲を狭められる（moduledoc 自身がこの危険を書いている）。
  > 対象ファイル: `world-server/lib/world/gateway_notify.ex`, `auth-server/lib/auth/`（参考実装）

- **入口ゲートの `AccessGate` 集約、個人データ運用の文書化、Room 鍵 push 型 epoch ヒント、署名付き HostDelegation・S2S 連合（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `world-server/lib/world/`

### auth-server・assets-server

- **読み取り系の緩い rate limit、年齢区分の refresh 時再評価、アドバイザリのトリアージ手順の定型化（継続）** `0`
  > 前回提案を持ち越し。日次監査（`daily-deps-audit.yml`）が入ったので、赤になったときの対応手順（到達可能性メモの書式）を `review-lessons.mdc` 側に置くとよい。
  > 対象ファイル: `assets-server/lib/assets_web/`, `auth-server/lib/auth/`, `.github/workflows/daily-deps-audit.yml`

## 技術評価層 — 共通契約層

### protocol/ ・ client/shared-sim

- **Formula の Ring 1 効果を「最後に Formula を書いたアクター」の権限で評価する（新規・weaknesses の具体策）** `0`
  > `FormulaRoot` に作者 sub を持たせ、`apply_logic_ring1_effect` で人の編集と同じ ACL 関数を通す。あわせて、compile 時に書き込み先が Formula と同じ区画所有者を持つかを確かめ、外れたら `UNRESOLVED_NODE` にする。Resonite の ProtoFlux が「Slot の所有者権限で動く」のに近い形。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/formula_registry.rs`, `client/host-server/src/live_edit/snapshot.rs`, `client/host-server/src/edit/acl/`

- **Formula DSL の fuzz と、AST 差分の性質テスト（新規）** `0`
  > 字句・構文・型検査は外部入力（ユーザーが書く式）を受けるので、`protocol/fuzz/` と同じ cargo-fuzz の枠で `parse → typecheck → format → parse` の往復を回す。AST 差分は「差分を当てた結果 = 目標の AST」を既存の決定的 PRNG で生成した木で確かめる。`proptest` を使うなら新規依存なので人の承認に回す。
  > 対象ファイル: `client/shared-sim/src/dual_ast/ast/formula_dsl/`, `client/shared-sim/src/dual_ast/diff/`, `protocol/fuzz/`

- **部屋全体の Logic 予算を超えたとき、どのコンポーネントを止めたかを Inspector に出す（継続・縮小）** `0`
  > `MAX_LOGIC_OPS_PER_TICK`（4096）はカーネル全体、`MAX_RING1_WRITES_PER_SEC_PER_COMPONENT`（4）はコンポーネント単位で既にある。足りないのは「止めた理由の可視化」で、作者が自分の Formula が間引かれていることに気づけない。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/effects.rs`, `client/app/src/spatial_lens/`

- **AVBD に ConeCollider を足すか、円錐を凸包近似に落とす経路を用意する（新規）** `0`
  > ConeMesh は描画できるが、AVBD は円錐の衝突を持たないと明記されている（非保証として正しい）。コンポーネント表にある形と、ソルバーが解ける形の差を埋めるか、Inspector で「この形は物理に参加しない」と見せる。
  > 対象ファイル: `client/shared-sim/src/rigid_solver/avbd/`, `client/shared-sim/src/scene_store/components/catalog.rs`

- **SceneStore と Undo の性質テスト、音声チェックポイントの欠落率メトリクス、LBVH の Karras 並列構築（継続）** `0`
  > 前回提案を持ち越し。AVBD の SAP を LBVH に寄せるかどうかの判断材料にもなる。
  > 対象ファイル: `client/shared-sim/src/scene_store/`, `client/shared-sim/src/spatial/`

## 技術評価層 — ホストユーザー端末

### client/app ・ client/host-server

- **snapshot キャッシュに「封緘済みのバイト列」を持ち、ヒット時の深いコピーと再署名を省く（新規・W4 の続き）** `0`
  > `SceneSnapshotCache` はヒット時も `(*cached.scene_snapshot).clone()` で深いコピーをし、毎回署名と封緘をやり直す（`snapshot_query.rs` L194-300）。宛先ごとに封緘鍵が違うなら封緘前の encode 済みバイト（`Bytes`）までをキャッシュし、署名は tip 単位で 1 回にすれば、Interest 進入が重なったときの CPU を下げられる。
  > 対象ファイル: `client/host-server/src/snapshot_query.rs`

- **`system_ui` → UIX の Phase B（`AdaptedLayout` 廃止）をスライスとして切り、期日を置く（新規）** `0`
  > weaknesses の並走の指摘への具体策。Context Radial が UIX に移った今、ダッシュボードの各ページを UIX へ移す順番と、`system_ui` を消す条件を 1 枚にする。
  > 対象ファイル: `client/app/src/system_ui/`, `client/app/src/world_ui/`, `.workspace/roadmap/slices/`

- **Dev Tool を XR に出す（新規・目標）** `0`
  > `dev_tool/mod.rs` は Desktop 限定と明記している。XR では手首メニューか Context Radial から開ければ、VR 内での検証がしやすくなる。
  > 対象ファイル: `client/app/src/dev_tool/`, `client/app/src/surface/xr/`

- **Desktop / XR surface から「ツール状態」を切り出す、参加者一覧からの kick / co-editor 付与、`allow_p2p` の判定表、make-before-break 交代、AEC / ML ノイズ抑制、Windows 配布物のコード署名と自動更新（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `client/app/src/surface/`, `client/app/src/system_ui/dash/room/`

## 技術評価層 — 転送・公開エッジ

### relay-server / relay-agent / wt-gateway / edge

- **WAN ACL に `…/edit_log` を足し、WAN E2E で増分 catchup を固定する（新規・weaknesses の具体策）** `0`
  > `…/snapshot` と同じ形で queryable / get の許可を足し、`check-wan-acl-e2e-coverage.sh` に加える。
  > 対象ファイル: `relay-server/config.wan.json5`, `relay-server/config.wan.e2e.json5`, `.scripts/check-wan-acl-e2e-coverage.sh`

- **wt-gateway の内部 HTTP を手書きパーサから既存の HTTP 実装へ寄せる（新規・人に回す）** `0`
  > `internal_http.rs` L229-302 は HTTP/1.1 を手で読む。loopback 限定・定数時間比較・本文上限はあるが、ヘッダの解釈（`Content-Length` の重複、chunked）で将来ずれる余地がある。workspace に既にある依存（hyper 系が使えるなら）で置き換えるか、受け付ける形を「単一 `Content-Length`・chunked 拒否」と明記してテストで固定する。依存を足す場合は人の承認に回す。
  > 対象ファイル: `wt-gateway/src/internal_http.rs`

- **`architecture/wt-gateway.md` を新設し、`overview.md` の目標構成に Web Guest 経路を足す（新規）** `0`
  > weaknesses の文書の指摘への具体策。保証表は `wt-gateway/src/lib.rs` L1-49 の内容をそのまま正本に移せばよい。
  > 対象ファイル: `.workspace/0_doc/architecture/`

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

- **client の clippy を `--all-targets` にし、当日の 45 件を先に直す（新規・weaknesses の具体策）** `0`
  > `rust-ci.yml` L48 と `ci.sh` L31。wt-gateway と同じ形にそろえる。
  > 対象ファイル: `.github/workflows/rust-ci.yml`, `.scripts/ci.sh`

- **ローカル CI の world コンテナに `client/web-guest/static/public` を読み取り専用でマウントする（新規・weaknesses の具体策）** `0`
  > P1-3 の `ALCHEMY_PROTOCOL_TESTDATA` と同じ形で環境変数を渡し、無ければ明示的に失敗させる。
  > 対象ファイル: `world-server/docker-compose.yml`, `.scripts/ci.sh`, `world-server/test/world_web/plugs/web_guest_static_test.exs`

- **5,000 行級のテストファイルを振る舞い単位で分ける（新規）** `0`
  > 本番コードは 500 行以下になったが、テストは `host-server/src/sim/tests.rs`（5,221 行）、`edit/tests.rs`（4,594 行）、`room_controller_test.exs`（3,591 行）など 500 行超が 60 件ある。本番と同じく「保証 = フォルダ、振る舞い = ファイル」で `tests/` を切ると、失敗したテストの意図が読みやすくなる。ゲートにはせず、2,000 行超を警告に出すところから。
  > 対象ファイル: `client/host-server/src/sim/tests.rs`, `client/host-server/src/edit/tests.rs`, `world-server/test/world_web/controllers/room_controller_test.exs`

- **`allow(dead_code)` の件数と分類を PR ログに出す（継続・具体化）** `0`
  > `check-pr-hygiene.sh` に足すのが最短。分類（未結線 / テスト専用 / 公開API）とスライス ID を直前行に必須にする。
  > 対象ファイル: `.scripts/check-pr-hygiene.sh`

- **`Auto update PR branches` のトークンを登録し、未設定時は skip にする（新規・人の作業を含む）** `0`
  > トークンの登録は人の作業。ワークフロー側は前段で secret の有無を判定して neutral に落とす。
  > 対象ファイル: `.github/workflows/auto-update-branch.yml`

- **ステップ時間と失敗理由の記録、packed revision / overlay CAS の性質テスト（継続）** `0`
  > 前回提案を持ち越し。
  > 対象ファイル: `.scripts/ci.sh`

### プロジェクト全体設計

- **保証表のセルを「現行の保証 / 非保証」だけにし、経緯は参照スライス表へ逃がす。並走を始めるスライスには `retires:`（旧系統の引退条件）を必須にする（新規）** `0`
  > weaknesses の文書と並走の指摘への具体策。どちらも `check-pr-hygiene.sh` の既存の検査（§1 の `architecture/` 欄、§2 の frontmatter）に 1 項目足すだけで機械化できる。
  > 対象ファイル: `.workspace/0_doc/architecture/`, `.scripts/check-pr-hygiene.sh`, `.workspace/roadmap/slices/`

- **出荷速度に見合う「否定系テスト」のレビュー観点（新規）** `0`
  > 10 日で 367 コミット、1 PR 3,000〜4,000 行の規模が続いている。今回の Formula の権限迂回は、機能単体のテストは厚いが「既存の保証を新機能が迂回しないか」の否定系テストが無かったことで生じた。`code-review.mdc` に「新しい書き込み経路を足す PR は、既存の ACL / ロック / 区画の否定系テストを 1 本以上持つ」を入れる。
  > 対象ファイル: `.cursor/rules/code-review.mdc`, `.cursor/rules/review-lessons.mdc`

- **未成年保護の 4 層（auth・world・relay・client）を 1 枚の保証表にまとめる（継続）** `0`
  > 前回提案を持ち越し。Web Guest（ブラウザ参加）が増えたので、ゲストの年齢区分の扱いも同じ表に載せる。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`
