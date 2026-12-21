# Alchemy — マイナス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-22）

> 評価対象コミット: `main` `5054ae31`（#937 マージ直後）。前回（自系統）`460f83b` から 367 コミット、PR は #635〜#937（前回改善計画 P0〜P2、Web Guest / WebTransport Gateway x0155〜x0169、AVBD 剛体ソルバー s-787〜s-815、500 行ルールの二層分割 s-830〜s-847、UIX Wave 1〜5、共有 Inspector / Context Radial、FlatBuffers FrameDelta s-897〜s-899、Formula カーネル s-909〜s-914、Dev Tool / ConeMesh s-701 / s-926 / s-720）。
> 判定はすべて当日のコード再読とローカル実行に基づく。第2評価者（`gpt/`）の文書は参照していない。
> 前回マイナス（まとめ W1〜W13・-20、自系統 8 件・-13）の再判定は末尾の「前回指摘の再判定」節にまとめた。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

| 観点 | 当日 | 前回 |
|:---|---:|---:|
| world-server | 0 | -2 |
| client/host-server | -2 | -3 |
| client/app | 0 | -2 |
| relay-server / relay-agent / wt-gateway | -1 | 0 |
| テスト戦略 | -2 | -1 |
| 変更容易性・保守性 | -3 | -2 |
| プロジェクト全体設計 | -2 | -3 |
| **合計** | **-10** | **-13** |

---

## 技術評価層 — 運営側コア

### auth-server / assets-server / world-server

（当日マイナスなし。前回の S25 件数しきい値（world -2）は `World.Verifier.verify_ripple/3` 経由の権限ベース判定へ移り closed。`hex.audit` も 3 サービスとも緑。）

## 技術評価層 — ホストユーザー端末

### client/host-server

- **Formula / Dual-AST の Ring 1 書き込みが、編集レーンの RBAC・保護ロック・サブツリー ACL・`ContextRadialRoot` 本人限定の外を通る。Formula を作れる人は、触れないはずの部品を Formula 経由で書き換えられる（新規）** `-2`
  > 人が出す編集（`EditProposal`）は、co-editor RBAC・`SCENE_FLAG_LOCKED`・`EDIT_SCOPE_OWNER_SUB`・s-888 の「`ContextRadialRoot` 配下は本人のみ」を 1 回の台帳ロックで検査する（`edit/acl/subtree_lock.rs` L20-143、`trust-boundary.md` の op 別表）。ところが Formula の `SetField` / `SetNodeActive` / `SetComponentEnabled` が生む Ring 1 効果は、`build_component_prop_write`（`shared-sim/.../formula_registry.rs` L157-173）で「対象が Logic 役割でないこと・種別と有限性」だけを確かめ、host の `apply_logic_ring1_effect`（`live_edit/snapshot.rs` L197-260）がそのまま台帳に書いて host 署名つき `EditCommit` にする。対象部品の所有区画、保護ロック、`ContextRadialRoot` 配下かどうかは一度も見ない。Formula の書き込み先（ComponentRef / EntityRef）を設定する `SetField` の ACL も、Formula 自身が載る実体だけを検査し、参照先は検査しない（`edit/` 配下に参照先検査は 0 件）。
  > その結果、co-editor（または owner）が自分の区画に Formula を置き、書き込み先を「ロック済みの部品」「他人の区画」「他人の Context Radial」に向けると、人の編集では拒否される変更が Logic 経由で毎 tick（コンポーネントあたり 4 回 / 秒まで）永続化される。`trust-boundary.md` L18 は「Logic 駆動 Ring1 はアクター RBAC / 保護ロック / サブツリー ACL / SoftLease の外」と非保証に書いており、隠してはいない。ただし S9 / S22 / s-888 で積み上げた権限の保証を、同じ部屋の別機能が丸ごと迂回できる構造は「何を保証するか」の一貫性を崩している。現状は world が `editor` role と `co_editor_subs` を本番で配らないため、実効の編集者はほぼ Privileged に限られ、悪用は潜在的に留まる。この点で -3 ではなく -2 とした。co-editor の本番付与（前回提案）を入れた瞬間に顕在化する。
  > 改善方針: (1) Formula を書き込んだ（最後に `SetField` した）アクターを `FormulaRoot` に記録し、Ring 1 効果の適用時に同じ ACL 関数（`op_blocked_by_subtree_acl_locked` / `op_blocked_by_protection_lock_locked` / s-888 判定）をそのアクターとして通す。(2) より単純には、Formula の書き込み先を「`FormulaRoot` と同じ有効区画所有者を持つ実体」に限り、区画外・ロック済み・`ContextRadialRoot` 配下は compile 時に `UNRESOLVED_NODE` として fail-closed にする。(3) 否定系テスト（ロック済み部品・他人区画・他人の Radial を Formula で書く）を `edit/acl/tests.rs` に足す。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/formula_registry.rs`（L145-173）, `client/host-server/src/live_edit/snapshot.rs`（L197-260）, `client/host-server/src/host_loop/tick/dual_ast.rs`（L80-108）, `client/host-server/src/edit/acl/subtree_lock.rs`, `.workspace/0_doc/architecture/trust-boundary.md`（L18）

### client/app

（当日マイナスなし。前回の肥大移転（-2）は本番コード 500 行超 0 件で closed。）

## 技術評価層 — 転送・公開エッジ

### relay-server / relay-agent / wt-gateway

- **WAN の zenohd ACL が `…/edit_log` を許可しておらず、S16 の増分 catchup が WAN では届かない。正本（`trust-boundary.md`）が自らこの穴を書いたまま放置されている（新規）** `-1`
  > `relay-server/config.wan.json5` と `config.wan.e2e.json5` の許可キーは `…/edit` まで（L80-229 の 8 か所）で、`…/edit_log` は 1 件も無い。`default_permission: deny` なので、WAN のクライアントが EditCommit の欠落を検知して `…/edit_log` に問い合わせても応答が来ず、全量 snapshot へ落ちる。snapshot 側は P1-1 でキャッシュとトークンバケットが入ったので host が倒れることはないが、増分 catchup（`op_chain_hash` の連続性検証つき）という S16 の設計意図が WAN で効かず、レート制限に当たれば収束が遅れる。`trust-boundary.md` L95 の非保証欄は「現行 `config.wan*.json5` は `…/edit` のみ・`default_permission: deny` のため catchup が届かず snapshot へ落ちうる」と明記しており、気づいている穴をそのまま残している点を減点した。
  > 改善方針: host の `declare_queryable` と guest の `get` に対応する `…/edit_log` の許可を、`…/snapshot` と同じ形で ACL に足す。`.scripts/check-wan-acl-e2e-coverage.sh` に `edit_log` を加え、WAN E2E で「欠落 → catchup 応答 → snapshot を経ずに収束」を 1 本固定する。
  > 対象ファイル: `relay-server/config.wan.json5`, `relay-server/config.wan.e2e.json5`, `.workspace/0_doc/architecture/trust-boundary.md`（L95）, `.scripts/check-wan-acl-e2e-coverage.sh`

## 横断評価

### テスト戦略

- **client ワークスペースの clippy ゲートがテストコードを見ていない。`--all-targets` を付けると 45 件のエラーが出る（新規）** `-1`
  > CI（`rust-ci.yml` L48）とローカル CI（`.scripts/ci.sh` L31）は `cargo clippy --workspace -- -D warnings` で、`--all-targets` が無い。当日 Windows で `--all-targets` を付けると、`client` のテストバイナリで 43 件、`host-server` で 2 件のエラーになった。内訳は未使用 import（約 15 件・`scene/tests.rs`、`spatial_lens/extract/tests.rs`、`prefs/laser.rs` ほか）、`field_reassign_with_default`（23 件）、`clone_on_copy`、定数 assert、`FRAC_1_SQRT_2` の近似値など。一方で `wt-gateway` は `--all-targets` でゲートしており（L342, L347）、同じリポジトリでテストの扱いが割れている。`review-lessons.mdc` は「テストでも `unwrap_used` / `expect_used` を満たす」と書くが、それを機械で確かめる経路がない。
  > テストの未使用 import 自体は実害が小さいが、500 行ルールでテストを `tests.rs` へ大量に外出しした直後なので、外出しで生じた死んだ import がそのまま残っている。テストが 2,482 件まで増えた今、テストコードの品質が誰にも検査されていない状態は放置すると負債になる。
  > 改善方針: `rust-ci.yml` と `ci.sh` の client clippy を `--all-targets` にする（一度にやるなら当日の 45 件を直してから）。テストで許したい lint は `#[cfg_attr(test, allow(...))]` ではなく、`tests.rs` 冒頭に理由つきで局所許可する。
  > 対象ファイル: `.github/workflows/rust-ci.yml`（L48）, `.scripts/ci.sh`（L31）, `client/app/src/scene/tests.rs`, `client/app/src/spatial_lens/extract/tests.rs`, `client/app/src/prefs/laser.rs`, `client/host-server/src/edit/tests.rs`

- **ローカル CI（`.scripts/ci.sh world`）が `main` で 3 件失敗する。x0167 の Web Guest 静的配信テストがリポジトリ相対パスに依存し、Docker の world コンテナには `client/` が無い（新規）** `-1`
  > 当日 `./.scripts/ci.sh world` を実行すると 485 tests, 3 failures。3 件とも `WebGuestStaticTest`（`world-server/test/world_web/plugs/web_guest_static_test.exs` L8-11, L23-47）で、`Path.expand("../../../../client/web-guest/static/public", __DIR__)` を前提にしている。GitHub Actions の World CI はリポジトリ全体をチェックアウトした上で `mix test` を走らせるので緑になるが、ローカル CI は `world-server/` だけをマウントした Docker で走るため `/client/web-guest/static/public/_headers` が無く 404 と `File.Error` になる。
  > 同じ種類の問題は P1-3 で `protocol/testdata` について一度解決している（`ci.sh` L154-158 は「マウントが無ければ黙って通らず明示的に落ちる」よう `ALCHEMY_PROTOCOL_TESTDATA` を渡す）。その教訓が x0167 で再適用されず、「PR 前に `ci.sh` を通す」という運用（`pr-workflow.mdc`）が `main` で成り立たなくなった。GitHub 側の緑を根拠にローカルの赤を無視する癖がつくと、ローカル CI の価値が下がる。
  > 改善方針: `world-server/docker-compose.yml` に `client/web-guest/static/public` を読み取り専用でマウントし、`ALCHEMY_WEB_GUEST_STATIC_DIR` のような環境変数で場所を渡す。テストは環境変数を優先し、無ければリポジトリ相対、どちらも無ければ明示的に失敗させる（P1-3 と同じ形）。
  > 対象ファイル: `world-server/test/world_web/plugs/web_guest_static_test.exs`（L8-11）, `.scripts/ci.sh`（L154-166）, `world-server/docker-compose.yml`

### 変更容易性・保守性

- **Sheet → Arena の写しと SimPatch の 2 本の書き込み経路は、順序と勝ち負けが表で固定されたが、並走そのものは残る（前回 -1 を partial・据え置き）** `-1`
  > P2-3（#645）で `sim/epoch/mod.rs` L3-20 に「Carry-Over → Sheet sync → SimPatch（同一列は SimPatch が勝つ）→ TELEPORT 再主張」の表が入り、`live_edit/mod.rs` L34-53 の文書も S26 時点に合った。前回の「不変条件が 1 か所に集約されていない」「文書が古い」は解消した。ただし 2 本の書き込み経路は残り、引退条件（`scene_store_sim_arena.md` §9）にも期日が無い。構造としての並走は open のまま。
  > 改善方針: Sheet sync を「SimPatch を積まない構造編集（FrameBridge 密経路）」に限る、と範囲を狭めたうえで、残りを SimPatch に寄せる期日をスライスで切る。
  > 対象ファイル: `client/host-server/src/sim/epoch/mod.rs`（L3-20）, `client/host-server/src/sim/epoch/step.rs`（L149）, `client/host-server/src/sim/epoch/queue.rs`（L188-194）

- **`allow(dead_code)` は 120 → 109 件と微減し、一部に「P2-2: 未結線 / 公開API」の分類が付いたが、大半は理由なしか古い理由のまま（前回 -1 を partial・据え置き）** `-1`
  > P2-2（#644）で `lighting/mod.rs` L60, L87、`material/mod.rs` L35-51, L185, L404 などに「P2-2: 未結線 — prod は … を使う」「P2-2: 公開API」の分類が付いた。一方で `inventory/drive.rs` L18, L146, L272、`api/world_token.rs` L23、`mesh/glb_decode.rs` L185、`mesh/primitives.rs` L69 などは理由が無いか「reserved … later」のままで、`client/` 全体は 109 件（うち `client/app` 87 件）。前回提案した「件数を CI に出す」も入っていない。500 行ルール（`check-pr-hygiene.sh` §4）を機械化できたのに、同じ枠組みに件数の可視化を載せていない。
  > 改善方針: `check-pr-hygiene.sh` に「変更ファイルで `allow(dead_code)` を新規追加する場合は直前行に分類（未結線 / テスト専用 / 公開API）とスライス ID を必須」の検査を足し、PR ログに総数を出す。「公開API」は crate 外から使われていないなら `pub(crate)` + 削除を優先する。
  > 対象ファイル: `client/app/src/inventory/drive.rs`, `client/app/src/api/world_token.rs`, `client/app/src/mesh/`, `.scripts/check-pr-hygiene.sh`

- **新旧の実装系統を並走させたまま新しい系統を足す傾向が、UI と物理で目立ってきた（新規）** `-1`
  > UI は、手書きレイアウトの `system_ui`（23,265 行・前回 22,669 行）と、新しいコンポーネント駆動の UIX（`world_ui` 6,832 行・s-866〜s-870）と、`ui-core` / `ui-text` の 3 層が並ぶ。s-870 は Context Radial を UIX へ移し「`system_ui` 側の `AdaptedLayout` 廃止（Phase B）」を後続に置いたが、Phase B の期日やスライスは無い。物理は XPBD（`xpbd/` 1,477 行）、既定の AVBD（`rigid_solver/avbd/`）、比較用の Rapier（optional feature）の 3 経路になり、AVBD の広域判定は既存の LBVH（`spatial/`）を使わず独自の SAP を毎 tick ソートする（`avbd/narrowphase/broadphase.rs` L36-67）。60Hz Frame も FlatBuffers に移った一方で `…/snapshot` は Protobuf `RenderFrame` のまま残る（これは意図的な分離として文書化されている）。
  > どれも単独では理由がある。ただ、10 日でクライアントが 91,493 → 127,335 行、shared-sim が 21,305 → 45,104 行に増えるなかで、引退条件を持たない並走が積み上がると、変更の影響範囲が読みにくくなる。前回の W9（状態表現の並走）と同じ根を持つ。
  > 改善方針: 並走を始めるスライスに「旧系統の引退条件と期日」を frontmatter 項目として必須にし（`check-pr-hygiene.sh` §2 の frontmatter 検査に `retires:` を追加）、`system_ui` → UIX の Phase B、XPBD と AVBD の責務の境界（アバター拘束 / 剛体）を `12_shared_sim.md` に表で書く。
  > 対象ファイル: `client/app/src/system_ui/`, `client/app/src/world_ui/`, `client/shared-sim/src/xpbd/`, `client/shared-sim/src/rigid_solver/`, `.workspace/roadmap/slices/world-editing/s-870-context-radial-local-uix-rebuild.md`

### プロジェクト全体設計

- **`architecture/` は更新されるようになったが、保証表がスライス ID つきの変更履歴になりつつあり、読める正本ではなくなってきた。古い記述も残る（新規・前回 W2 の後継ではなく性質の違う指摘）** `-1`
  > 前回の「1 行も更新されていない」は完全に閉じた（当日までに `architecture/` を触ったコミットは 119 件、PR 本文の欄は CI で検査）。代わりに、表の 1 セルに数十のスライス ID と経緯が連なる書き方が常態化した。`trust-boundary.md` の Web Guest 節（L54）は 1 行（1 段落）で約 3,900 字、`client.md` L33・L49 のセルもスライスごとの追記が数珠つなぎになっている。外部レビューで「何を保証しないか」を確かめたい人が、経緯の中から現行の性質を拾い出す必要がある。
  > 古い記述も残る。`client.md` L49 は host の配信を「signed 30Hz 純デルタ」「encode は worker 内 protobuf」と書くが、s-899（#915）で 60Hz の FlatBuffers `FrameDelta` に移っている。`overview.md` は `wt-gateway/` に触れず、`wt-gateway` 単体の保証表（`architecture/wt-gateway.md`）も無い（保証は `trust-boundary.md` の段落と `current/08_relay.md` に分散）。
  > 改善方針: 各セルは「現行の保証 / 非保証」だけを書き、経緯（スライス ID の列）は末尾の「参照スライス」表へ逃がす。1 セル 400 字の目安を `check-pr-hygiene.sh` で警告にする。`client.md` L49 を s-899 に合わせ、`architecture/wt-gateway.md` を新設して `overview.md` の目標構成に Web Guest 経路を足す。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`（L54）, `.workspace/0_doc/architecture/client.md`（L33, L49）, `.workspace/0_doc/architecture/overview.md`

- **`Auto update PR branches` ワークフローが `main` の push ごとに失敗し続けている（12-19 以降 60 回以上、成功 0 回）（新規）** `-1`
  > #851 で入った `auto-update-branch.yml` は、`secrets.UPDATE_BRANCH_TOKEN` が無いと fail-closed でジョブを落とす（L36-42）。トークンが設定されないまま 2 日以上が過ぎ、`gh run list` では当日までの全実行が failure。`main` の各コミットに赤い ✗ が付くため、本当に壊れた CI（前回の World CI の赤のような）が埋もれる。fail-closed の設計自体は正しいが、「失敗を可視化する」目的なら 1 回の警告で十分で、push のたびに赤を量産するのは監視の信号対雑音比を下げる。トークンの登録は人の作業だが、ワークフローを入れた PR の完了条件に含めるべきだった。
  > 改善方針: トークンを登録する。登録までは `if: ${{ secrets.UPDATE_BRANCH_TOKEN != '' }}` 相当の前段ジョブで skip（neutral）にし、未設定は `daily-deps-audit.yml` と同じ日次ジョブで 1 回だけ警告する。
  > 対象ファイル: `.github/workflows/auto-update-branch.yml`（L8-42）

---

## 前回指摘の再判定（ルール A：コード側の回帰）

### まとめ 2026-12-12（W1〜W13・-20）

| # | 前回の指摘（採用点） | 判定 | 根拠（当日再読） |
|:---:|:---|:---:|:---|
| W1 | S24 `RenderFrame` 拡張が `PROTOCOL_PIN` 未更新で署名互換を破壊（-3） | **closed** | #636 で `0.29.0-s24` へ更新し、`PREVIOUS_PROTOCOL_PIN` と `protocol_pin_matches`（`protocol/src/frame_tick.rs` L26-36）、golden バイトの互換テスト `protocol/tests/render_frame_pin_compat.rs` と専用 CI ジョブ（`protocol-ci.yml` の `render-frame-pin-compat`）を追加。s-899 でさらに `0.30.0-s899` へ上げ、`tests.rs` L425-428 で新旧の不一致を固定 |
| W2 | S1〜S28 が `architecture/` を 1 行も更新していない（-3） | **closed** | #638 で `trust-boundary.md` に「編集 op（12 種＋バッチ）× 発行者 × 検証 × 失敗時」の表（L100-120）。以後 119 コミットが `architecture/` を更新。PR テンプレートに欄（`.github/pull_request_template.md`）を置き、`check-pr-hygiene.sh` §1 が「更新した」と実差分の一致、「更新不要」の理由の非空を CI で検査。内容の読みやすさと一部の古い記述は上記の新規 -1 として別に計上 |
| W3 | S25 の破壊的 Save 拒否が件数しきい値（-2） | **closed** | `world/rooms/scene/save.ex` L188-203 の `ensure_save_ripple` が `Verifier.verify_ripple(room_id, :save, ctx)` を本番で呼び、`DefaultRippleEngine`（`verifier/default_ripple_engine.ex` L19-34）は「owner は全削除可、それ以外は canonical 実体の despawn を 1 件でも拒否、`actor_sub` 欠落は fail-closed」。Engine 障害は 422 ではなく `:storage_error` に分ける（L200-201）。`trust-boundary.md` の `save` 行にも反映 |
| W4 | snapshot queryable の全量構築・ロック競合・無制限（-2） | **closed** | `snapshot_query.rs` L192-300 の `SceneSnapshotCache` が tip キーの 1 件キャッシュを持ち、ヒット時は `live_edit` を取らず（`tip_watch` の原子読み）、ミス時は短いロックで COW 素材だけ取り、proto 構築はロック外。`SnapshotQueryLimiter`（L90-190）が `session_pub` 単位と匿名のトークンバケット（行 ≤256）を持つ。`queryables.rs` L153-154, L229 で結線。残る小さな改善（ヒット時の深いコピーと毎回の署名・封緘）は提案へ |
| W5 | `system_ui/mod.rs` 分割後の肥大移転（-2） | **closed** | s-830〜s-847 の二層分割で、テストと生成コードを除く本番 `.rs` / `.ex` 1,258 ファイルのうち 500 行超は **0 件**（最大 `host-server/src/edit/batch.rs` 487 行）。`check-pr-hygiene.sh` §4 が新規 500 行超と既存 500 行超への +50 行超を CI で拒否。`DashState` の境界整理は #643 |
| W6 | `decimal` / `hpax` の `hex.audit` 失敗（-1） | **closed** | 3 サービスの `mix.lock` は `decimal 3.2.1` / `hpax 1.1.1` / `mint 1.12.0`（auth・world は ash 3.42.1）。`daily-deps-audit.yml`（schedule 04:00 UTC）が当日も success。当日ローカルの world `hex.audit` も「No retired or security advisory packages found」 |
| W7 | 交代・CrashPromote の `op_chain_hash` 照合が本番で `None`、候補選択未配線、Planned の fail-open（-1） | **closed** | `boot_resume.rs` L296-356 が `ALCHEMY_EXPECTED_OP_CHAIN_HASH`（64 hex・不正は起動エラー）を読み、Planned は `apply_planned_handover_from_wire` に渡して失敗時は起動を止める。`sim_state/quarantine.rs` L135-143 で「tip が進んでいるのに期待値が無い」「Planned で `scene_snapshot` 欠落」「Crash 候補が全滅」を個別のエラーにし fail-closed。CrashPromote は `crash.rs` L106-120 の `apply_best_crash_scene_promotion` 経由で `select_best_crash_scene_candidate` を通る。残件（期待値を注入する側＝world / HostSupervisor が未実装）は `trust-boundary.md` の非保証に明記されており、提案へ移した |
| W8 | `operator_prefs` の epoch テストが Windows 全件実行で 6 件失敗（-1） | **closed** | `prefs/operator/vault_sync.rs` L13-51 で `RememberClearEpoch` 型にし、テストはスレッドローカルの上書き（L305-345 の `RememberClearEpochGuard`）で自前のインスタンスを使う。当日 Windows で `cargo test --workspace --no-fail-fast` が **2,482 passed / 0 failed / 2 ignored** |
| W9 | 状態表現の並走（Sheet → Arena + SimPatch）（-1） | **partial（-1 据え置き）** | 順序と競合の表、文書の更新は済み。並走そのものは残る（上記） |
| W10 | `allow(dead_code)` 倍増と古い理由（-1） | **partial（-1 据え置き）** | 120 → 109 件、一部に分類ラベル。大半は未分類で CI 可視化なし（上記） |
| W11 | S28 Hierarchy フィルタ／EntityId 採番が未配線（-1） | **closed** | フィルタはキーボード入力欄に結線（`spatial_lens/extract/state/text_edit.rs` L26、`surface/desktop/winit_handler/keyboard.rs` L146、テスト `p2_2_hierarchy_filter_field_accepts_keyboard_and_filters_rows`）。EntityId は host が `alloc_next_entity_id`（`host-server/src/live_edit/ops/node.rs` L143, L201）で採番し、client は Commit の `new_entity_id` を受けて追従（`bus/edit/mirror.rs` L262-267） |
| W12 | 通報証拠の PUT 後に DB 同時喪失すると削除義務がログ止まり（-1） | **closed** | `voice_reports/intake.ex` L199-218 で PUT の**前**に `put_pending` 墓標を記録し、記録できなければ PUT しない。PUT 後に DB を失っても墓標が残るため、削除義務がログだけに残ることはない。`pending` のまま残った行は 1 時間後の purge が回収する（`purge.ex` L19, L47-72） |
| W13 | オーバーレイ脱スポーン再取得の打切り後の追跡（-1） | **closed** | `metrics/overlay_resync.rs` L15-22 の `OverlayResyncTracker` と `alchemy_host_overlay_resync_abandoned_total`（`metrics/render.rs` L174-178）で、打切りを観測可能な状態として残す |

**集計（まとめ 13 件）: closed 11 / partial 2 / open 0 / superseded 0**

### 自系統 2026-12-12 のマイナス（8 件・-13）

| # | 前回の指摘（点） | 判定 | 当日の扱い |
|:---:|:---|:---:|:---|
| 1 | S25 の破壊的 Save 拒否（world -2） | **closed** | まとめ W3 と同じ |
| 2 | snapshot queryable の全量構築（host -2） | **closed** | まとめ W4 と同じ |
| 3 | 交代時の `op_chain_hash` 照合（host -1） | **closed** | まとめ W7 と同じ |
| 4 | 肥大の移転（app -2） | **closed** | まとめ W5 と同じ |
| 5 | `operator_prefs` の並行テスト（テスト -1） | **closed** | まとめ W8 と同じ。ただしテストコードが clippy で検査されていない点を新規 -1 とした |
| 6 | Sheet → Arena と SimPatch の並走（保守性 -1） | **partial** | まとめ W9 と同じ |
| 7 | `allow(dead_code)` の倍増（保守性 -1） | **partial** | まとめ W10 と同じ |
| 8 | `architecture/` 未更新（全体設計 -3） | **closed** | まとめ W2 と同じ。内容の読みやすさは新規 -1 |

**集計（自系統 8 件）: closed 6 / partial 2**

前回改善計画（P0-1〜P2-4）は、P0・P1 の 6 項目がすべて文面どおりにコードへ入り、P2 は 4 項目中 2 項目が完全、2 項目が部分的に入った。改善計画が数日で実装される流れは今回も続いている。

### 基準回帰（ルール B）

前回評価以降、`evaluation.mdc` の採点基準・観点の変更は確認されなかった（`.cursor/rules/` の変更は、モジュール分割と ExDoc / rustdoc の規約、`review-lessons.mdc` の新設（#825）、レビュー・CI 修正の回数上限（#824）、`ci-gate` と自動マージ方針、`wt-gateway` の階層追記で、いずれも実装・運用側の規則）。評価基準そのものは変わっていないため、基準回帰 B は該当なし。
