# Alchemy — マイナス点統合一覧（まとめ / 2026-12-22）

> 評価対象: `main` `5054ae31`（#937 マージ直後）。第1評価者 [Opus 5.5](opus/opus-specific-weaknesses-2026-12-22.md)（-10）と第2評価者（第2系統・grok-4.7-high 代替）[弱み](gpt/gpt-specific-weaknesses-2026-12-22.md)（-7）の独立評価を統合した。両者の union を採り、重みが割れた項目は根拠に基づき採用点を決めた。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

---

## 技術評価層 — 共通契約層

### protocol/ ・ host-server

- **W2: 保証表・protocol 正本が `…/frame*` を 60Hz と書く一方、host の本番配信は `NET_HZ=30` のまま** `-2`（第2系統 -2 / Opus なし → 採用 -2）
  > s-899 は 60Hz デルタのワイヤ形式を FlatBuffers へ切り替えたが、`host_loop` は `PHYSICS_HZ=60` / `NET_HZ=30` のままで `publish.rs` は `PHYSICS_PER_NET` ごとにだけ Frame を出す。にもかかわらず `protocol.md`・`current/07_protocol.md`・`trust-boundary.md` は `…/frame*` を 60Hz と記載しており、実配信（30Hz、`client.md` L49 と `main.rs` 冒頭も 30Hz）と食い違っている。ワイヤ形式の切替と配信周期は別事実であり、正本を 30Hz（物理 60Hz）へ合わせるか、本当に 60Hz 配信へ上げるかをコードと文書で一致させる必要がある。
  > 対象ファイル: `client/host-server/src/host_loop/mod.rs:42-46`, `client/host-server/src/host_loop/tick/publish.rs:20`, `client/host-server/src/main.rs:4`, `.workspace/0_doc/architecture/protocol.md:5,51-53`, `.workspace/0_doc/architecture/current/07_protocol.md:120`, `.workspace/0_doc/architecture/trust-boundary.md:92,209`

## 技術評価層 — ホストユーザー端末

### client/host-server

- **W1: Formula / Dual-AST の Ring 1 書き込みが、編集レーンの RBAC・保護ロック・サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定を通らない** `-2`（Opus -2 / 第2系統 -1 → 採用 -2）
  > 人の編集（`EditProposal`）は co-editor RBAC・`SCENE_FLAG_LOCKED`・`EDIT_SCOPE_OWNER_SUB`・SoftLease・s-888 の `ContextRadialRoot` 本人限定を単一ロックで検査する。一方、Formula の `SetField` / `SetNodeActive` / `SetComponentEnabled` が生む Ring 1 効果は `apply_logic_ring1_effect` から台帳へ直接適用され、対象部品の保護ロック・所有区画・SoftLease・`ContextRadialRoot` を一切検査しない。`trust-boundary.md` L18 に非保証として明記されているものの、co-editor を本番付与した瞬間に権限迂回が顕在化する。Formula 書込アクター権限での ACL 適用、または同一区画・非ロック対象への限定と否定系テストが必要。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/formula_registry.rs:145-173`, `client/host-server/src/live_edit/snapshot.rs:197-270`, `client/host-server/src/host_loop/tick/dual_ast.rs:80-108`, `client/host-server/src/edit/acl/subtree_lock.rs`, `.workspace/0_doc/architecture/trust-boundary.md:18`

### client/app

- **W4: Dev Tool MVP が Desktop 本線のみで、XR の Context 発火が空実装** `-1`（第2系統 -1 / Opus なし → 採用 -1）
  > Desktop は `U` と Context から装備・先端選択・Inspector 起動まで結線されているが、XR 側の `ContextItemId::DevTool` はコメントのみで未処理。VR 創作が本線である以上、共有状態機械の XR 結線を進めるか、保証表上で Desktop 限定であることを明確に維持する必要がある。
  > 対象ファイル: `client/app/src/dev_tool/mod.rs:13-16`, `client/app/src/surface/desktop/app_frame/dev_tool.rs:80`, `client/app/src/surface/xr/core/frame/context_step.rs:214-216`

## 技術評価層 — 転送・公開エッジ

### relay-server

- **W3: WAN の zenohd ACL が `…/edit_log` を許可しておらず、S16 の増分 catchup が WAN で届かない** `-1`（Opus -1 / 第2系統 なし → 採用 -1）
  > `relay-server/config.wan.json5` / `config.wan.e2e.json5` の許可キーは `…/edit` までで `…/edit_log` が無く、`default_permission: deny` のため WAN では EditCommit 欠落時の増分 catchup が届かず全量 snapshot へ落ちる。`trust-boundary.md` L95 にもこの穴が書かれたまま放置されている。`…/snapshot` と同型の ACL 許可と WAN E2E 固定が必要。
  > 対象ファイル: `relay-server/config.wan.json5`, `relay-server/config.wan.e2e.json5`, `.workspace/0_doc/architecture/trust-boundary.md:95`, `.scripts/check-wan-acl-e2e-coverage.sh`

## 横断評価層

### テスト戦略

- **W5: client ワークスペースの clippy ゲートに `--all-targets` が無く、テストコードに 45 件のエラーが溜まっている** `-1`（Opus -1 / 第2系統 なし → 採用 -1）
  > `rust-ci.yml` L48 と `.scripts/ci.sh` L31 は `--all-targets` を付けずに clippy を実行しており、`wt-gateway` 側と基準が割れている。`--all-targets` を付けると 500 行分割時のテスト外出しで残った未使用 import や `field_reassign_with_default` 等 45 件のエラーが出る。45 件を解消したうえで `--all-targets` へ統一すべき。
  > 対象ファイル: `.github/workflows/rust-ci.yml:48`, `.scripts/ci.sh:31`, `client/app/src/scene/tests.rs`, `client/app/src/spatial_lens/extract/tests.rs`, `client/host-server/src/edit/tests.rs`

- **W6: ローカル CI（`.scripts/ci.sh world`）が `main` で 3 件失敗（x0167 の `WebGuestStaticTest` が Docker 未マウントの `client/` 相対パスに依存）** `-1`（Opus -1 / 第2系統 なし → 採用 -1）
  > GitHub Actions はリポジトリ全体をチェックアウトするため緑だが、ローカル CI の Docker world コンテナには `client/web-guest/static/public` がマウントされておらず 485 tests 中 3 failures になる。P1-3 で `protocol/testdata` に行った ro マウント＋環境変数注入と同じ解決を適用する必要がある。
  > 対象ファイル: `world-server/test/world_web/plugs/web_guest_static_test.exs:8-11`, `.scripts/ci.sh:154-166`, `world-server/docker-compose.yml`

### 変更容易性・保守性

- **W7: 状態表現の並走（Sheet → Arena 写し + SimPatch）が構造として残存（前回 W9・partial）** `-1`（Opus -1 / 第2系統 closed → 採用 -1）
  > P2-3 で実行順序と競合規則の表および `live_edit/mod.rs` の文書は整備されたが、2 本の書き込み経路そのものは残り引退期日も無い。Sheet sync の対象範囲を狭め、SimPatch への一本化期日を切る必要がある。
  > 対象ファイル: `client/host-server/src/sim/epoch/mod.rs:3-20`, `client/host-server/src/sim/epoch/step.rs:149`, `client/host-server/src/sim/epoch/queue.rs:188-194`

- **W8: `allow(dead_code)` が 120 → 109 件に微減したのみで、未分類・本番抑制が残存（前回 W10・partial）** `-1`（Opus -1 / 第2系統 -1 → 採用 -1）
  > 一部に P2-2 の分類ラベルは付いたが、大半は理由なしか古い注記のまま `client/` 全体で 109 件（`client/app` 87 件）残る。`check-pr-hygiene.sh` に新規追加時の理由必須チェックと総数ログを入れるべき。
  > 対象ファイル: `client/`（`allow(dead_code)` 109 件）, `client/app/src/sync/epoch_view/hierarchy.rs`, `client/app/src/inventory/drive.rs`, `.scripts/check-pr-hygiene.sh`

- **W9: 新旧の実装系統（`system_ui` / UIX、XPBD / AVBD / Rapier）を引退条件なしに並走させる傾向** `-1`（Opus -1 / 第2系統 なし → 採用 -1）
  > UI は `system_ui`（23k 行）と UIX（`world_ui` 6.8k 行）が並走し、`AdaptedLayout` 廃止（Phase B）の期日が無い。物理も XPBD / AVBD / Rapier の 3 系統が並び、AVBD 広域判定は既存 LBVH ではなく独自 SAP を持つ。並走開始スライスに引退条件・期日（`retires:`）を必須化すべき。
  > 対象ファイル: `client/app/src/system_ui/`, `client/app/src/world_ui/`, `client/shared-sim/src/xpbd/`, `client/shared-sim/src/rigid_solver/`, `.workspace/roadmap/slices/world-editing/s-870-context-radial-local-uix-rebuild.md`

### プロジェクト全体設計

- **W10: `architecture/` 保証表が変更履歴化し、古い記述と `wt-gateway` 保証表の欠落が残存（前回 W2 残件・partial）** `-1`（Opus -1 / 第2系統 -1 → 採用 -1）
  > S1〜S28 と PR 衛生 CI の導入により未更新問題自体は解消したが、`trust-boundary.md` L54（約 3,900 字）のように 1 セルへスライス経緯が数珠つなぎになり可読性が低下している。また `client.md` L22 の剛体ソルバー（XPBD 記述。既定は AVBD）と L49 の encode（protobuf 記述。Frame は FlatBuffers）が古く、`overview.md` にワイヤー可視化非保証や `wt-gateway` 未記載が残り、`architecture/wt-gateway.md` が無い。（`client.md` L49 の 30Hz 記述は実配信と一致しており、古い記述ではない。）
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md:54`, `.workspace/0_doc/architecture/client.md:22,49`, `.workspace/0_doc/architecture/overview.md:23`

- **W11: `Auto update PR branches` が `UPDATE_BRANCH_TOKEN` 未設定で `main` push ごとに常時失敗（60 回以上）** `-1`（Opus -1 / 第2系統 -1 → 採用 -1）
  > fail-closed 設計自体は妥当だが、トークン未設定のまま 12-19 以降の全 `main` push に赤い ✗ が付き続け、本来の製品 CI の赤を埋没させる。トークンを登録するか、未設定時は skip して日次ジョブで 1 回警告する運用へ切り替えるべき。
  > 対象ファイル: `.github/workflows/auto-update-branch.yml:8-43`

---

**採用マイナス合計: -13点（11項目）**
