# Alchemy 第2評価者 — 具体的な弱み（2026-12-22）

| 点数 | 基準 |
|:---:|:---|
| -1 | 動作はするが設計・品質に軽微な改善余地がある |
| -2 | 重要な機能・設計の欠如。放置すると拡張を阻害する |
| -3 | バグ・クラッシュ・性能劣化を生みうる明確な設計欠陥 |
| -4 | 価値命題・説明責任を損なう重大な欠如 |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥 |

`W*` は前回まとめを再判定した項目、`N*` は今回の追加。評価対象は `main` `5054ae31`。`#938` 以降の main 進行は対象外。

## 共通契約・配信周期

### protocol / host-server — Frame 周期の正本ずれ

- **保証表と protocol 正本が `…/frame*` を 60Hz と書く一方、本番配信は 30Hz のまま（N1）** `-2`
  > s-899 は 60Hz デルタのワイヤ形式を FlatBuffers へ切り替えた。`protocol.md`・`current/07_protocol.md`・`trust-boundary.md` は `…/frame*` を 60Hz と記す。一方 `host_loop` は `PHYSICS_HZ=60` / `NET_HZ=30` で、`publish.rs` は `PHYSICS_PER_NET` ごとにだけ Frame を出す。`main.rs` 冒頭も「network delta publish at 30Hz」と書く。クライアントの tick gap 判定や Interest 収束が 60Hz 到着を前提にすると、欠落扱いが早まる。ワイヤ形式の切替と配信周期は別事実なので、正本を 30Hz（物理 60Hz）へ戻すか、本当に 60Hz 配信へ上げるかをコードと文書で一致させる。
  > 対象ファイル: `client/host-server/src/host_loop/mod.rs:42-46`、`client/host-server/src/host_loop/tick/publish.rs:20`、`client/host-server/src/main.rs:4`、`.workspace/0_doc/architecture/protocol.md:5,51-53`、`.workspace/0_doc/architecture/current/07_protocol.md:120`、`.workspace/0_doc/architecture/trust-boundary.md:92,209`

**小計: +0 / -2 = -2点**

## ホストユーザー端末

### host-server — Logic / Formula の Ring 1 書込

- **Formula の汎用書込が増えたあとも、Ring 1 は保護ロック・サブツリー ACL・SoftLease を通らない（N2）** `-1`
  > `trust-boundary.md` は Logic 駆動 Ring 1 がアクター RBAC の外だと非保証に書いている。s-910 で Formula は `F32x3` を含む汎用 `SetComponentProp` を出し、host は `apply_logic_ring1_effect` から `apply_set_component_field` へ直接落とす。この経路は `SCENE_FLAG_LOCKED` も SoftLease も見ない。共同編集で Formula が本番 tick に載った今、ロックした FormulaRoot 配下や他者 SoftLease 中のコンポーネントをグラフが書き換えられる。人の Proposal と同じ門を通すか、許可する field 帯を明示して拒否する。
  > 対象ファイル: `client/host-server/src/host_loop/tick/dual_ast.rs:80-98`、`client/host-server/src/live_edit/snapshot.rs:197-270`、`client/host-server/src/live_edit/ops/node.rs:125-140`、`.workspace/0_doc/architecture/trust-boundary.md:18`

### client/app — Dev Tool の XR 未結線

- **Dev Tool MVP は Desktop 本線のみで、XR の Context 発火は空実装（N3）** `-1`
  > Desktop は `U` と Context から装備・先端選択・Inspector 起動まで結線されている。XR 側の `ContextItemId::DevTool` はコメントだけで処理しない。`dev_tool/mod.rs` も Desktop 本線を非保証に書いている。VR 創作が本線なら、共有状態機械を XR 入力へ結線するまで「装備できる」と保証表に書かない。
  > 対象ファイル: `client/app/src/dev_tool/mod.rs:13-16`、`client/app/src/surface/desktop/app_frame/dev_tool.rs:80`、`client/app/src/surface/xr/core/frame/context_step.rs:214-216`

**小計: +0 / -2 = -2点**

## 横断評価

### プロジェクト全体設計 — 保証表の残ドリフト

- **S1〜S28 同期のあとにも、保証表とクレート文書が実装済み範囲を古い非保証のまま残す（W2 残件）** `-1`
  > P0-2 で S1〜S28 の権限・ワイヤ・永続化は正本へ入った。残件は後続スライス分。`client.md` は host を「XPBD + user_root loco」「encode は worker 内 protobuf」と書き、既定ソルバーの AVBD と s-899 の FlatBuffers 配信を保証行に反映していない。`overview.md` と `shared-sim/src/lib.rs` は VR ワイヤー可視化を未保証とするが、s-913 の `dual_editor` は Desktop / XR の描画パスへ入っている。地図（`current/`）は新しいが、保証表の非保証が実装より遅れている。
  > 対象ファイル: `.workspace/0_doc/architecture/client.md:22,49`、`.workspace/0_doc/architecture/overview.md:23`、`client/shared-sim/src/lib.rs:20-22`、`client/app/src/dual_editor/mod.rs:1-2`、`.workspace/0_doc/architecture/current/10_client_app.md:59`

### 変更容易性・保守性

- **`allow(dead_code)` は 120 件から 109 件へ減ったが、本番経路の抑制がまだ広い（W10 残件）** `-1`
  > P2-2 の棚卸しで件数は減った。残件は `epoch_view/hierarchy.rs` の 9 件、`spatial_lens/gpu/pipeline_builders.rs` の 7 件、`material/mod.rs` の 5 件など、テスト以外でも `cfg_attr(not(test), allow(dead_code))` が残ること。完了スライスを指す注記の再発を防ぐには、未使用 API を削るか本番呼び出しへ結線する。
  > 対象ファイル: `client/`（`allow(dead_code)` 109 件）、`client/app/src/sync/epoch_view/hierarchy.rs:27-28`、`client/app/src/spatial_lens/gpu/pipeline_builders.rs`、`client/app/src/material/mod.rs`

### 開発者体験・CI

- **`UPDATE_BRANCH_TOKEN` 未設定のため、main への push ごとに Auto update PR branches が赤になる（N4）** `-1`
  > ワークフローはトークン未設定を fail-closed で落とす設計で、その判断自体は妥当。評価日時点の `5054ae31` を含む直近の main push で、このジョブだけが毎回 failure になっている。製品 CI（Rust / Protocol / World / E2E / WT Compose）は `#932` / `#929` で緑。赤が常態化すると、本当の回帰と運用欠落を見分けにくい。秘密をリポジトリへ置かず、トークンを設定するか、未設定時は skip して警告に落とす運用を人が決める。
  > 対象ファイル: `.github/workflows/auto-update-branch.yml:10,36-43`、[Auto update の失敗](https://github.com/FRICK-ELDY/alchemy/actions/runs/50829551885)

**小計: +0 / -3 = -3点**

**弱み合計: -7点（6項目）**
