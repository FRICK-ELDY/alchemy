# Alchemy メモ — 1 ファイル 500 行ルール リファクタリング スライス分割計画

* **種別**: `memo/` 実装分割（正本は各 [`../slices/code-hygiene/s-*`](../slices/code-hygiene/)）
* **日付**: 2026-12-20
* **根拠ルール**: [`.cursor/rules/implementation.mdc`](../../../.cursor/rules/implementation.mdc)（二層分割・500 行目安）· [`.scripts/check-pr-hygiene.sh`](../../../.scripts/check-pr-hygiene.sh)（CI 肥大化ガード）
* **状態**: 全 18 スライス発行済み（[#830](https://github.com/FRICK-ELDY/alchemy/issues/830)–[#847](https://github.com/FRICK-ELDY/alchemy/issues/847) · 全 149 ファイル網羅）

---

## 背景と棚卸し（2026-12-20 時点）

`check-pr-hygiene.sh` の対象（`*.rs` / `*.ex`、`*_test.exs` / `tests.rs` / `tests/` を除外）を全件計測すると、**500 行超のソースファイルは 149 件**ある。

計測方法: `#[cfg(test)] mod` ブロックを括弧対応で追跡して除外した「本体行数」で区分する。（初版は最初の `#[cfg(test)]` 位置で打ち切ったため 2 ファイルを誤分類していた。再計測で修正済み。）

| 区分 | 件数 | 内容 | 対応方針 |
|:---|---:|:---|:---|
| **A. インラインテスト外出しのみ** | **40** | 本体は 500 行以下。インラインテストで 500 行超 | **Wave 0** で `foo/mod.rs` + `foo/tests.rs` へ機械分離（振る舞い変更なし） |
| **B. 中規模（本体 501–1,000 行）** | **74** | 本体が 503–992 行 | **Wave 1 / 2** でテスト外出し＋責務単位の 1–2 段分割 |
| **C. 大規模（本体 1,000 行超）** | **35** | 本体が 1010–2667 行 | **Wave 1** 中心に保証単位の二層分割（`mod.rs` 配線専用＋操作別サブモジュール） |

---

## 依存関係と実行順序

```mermaid
flowchart TB
  S830["s-830 #830<br/>protocol・relay-agent・shared-sim のテスト外出し（17）"]
  S831["s-831 #831<br/>host-server・audio・voice・補助クレートのテスト外出し（12）"]
  S832["s-832 #832<br/>client/app のテスト外出し（11）"]
  S833["s-833 #833<br/>protocol・relay-agent・wt-gateway の分割（7）"]
  S834["s-834 #834<br/>shared-sim/scene_store の分割（3）"]
  S835["s-835 #835<br/>shared-sim の物理・Arena・DualAST・空間の分割（9）"]
  S836["s-836 #836<br/>host-server の起動・ティック・エポック・メトリクスの分割（8）"]
  S837["s-837 #837<br/>host-server の編集・インベントリ・RoomToken の分割（10）"]
  S838["s-838 #838<br/>client/app/scene の分割（3）"]
  S839["s-839 #839<br/>client/app/surface/desktop の分割（5）"]
  S840["s-840 #840<br/>client/app/surface/xr の分割（5）"]
  S841["s-841 #841<br/>client/app/spatial_lens の分割（7）"]
  S842["s-842 #842<br/>client/app/system_ui（Dash・layout・paint）の分割（10）"]
  S843["s-843 #843<br/>client/app の bus・sync の分割（6）"]
  S844["s-844 #844<br/>client/app 残余コア（host_supervisor・room・voice・mesh 等）の分割（10）"]
  S845["s-845 #845<br/>音声・Voice クレート群の分割（9）"]
  S846["s-846 #846<br/>支援クレート（ui-core・client-core・trust・ui-text・vcs-store・e2e-probe）の分割（7）"]
  S847["s-847 #847<br/>Elixir サーバー（world・assets・auth）の分割（10）"]
  S830 --> S833
  S830 --> S834
  S830 --> S835
  S831 --> S836
  S831 --> S837
  S832 --> S838
  S832 --> S839
  S832 --> S840
  S832 --> S841
  S832 --> S842
  S832 --> S843
  S832 --> S844
  S831 --> S845
  S831 --> S846
```

- **Wave 0**（3 スライス・40 ファイル）と **Elixir サーバー群**（`s-847`）は依存なしで着手できる。
- Wave 1・Wave 2 の各スライスは、同一クレート内の衝突を避けるため対応する Wave 0 スライスの完了後に進める（異なるクレート・ディレクトリ間は並行可）。

---

## 全 18 スライス一覧（全 149 ファイル）

### Wave 0: インラインテスト外出し（3 スライス / 40 ファイル）

| スライス | Issue | 対象範囲 | 件数 | 依存 |
|:---|:---|:---|---:|:---|
| [s-830](../slices/code-hygiene/s-830-refactor-test-extract-protocol-sim.md) | [#830](https://github.com/FRICK-ELDY/alchemy/issues/830) | protocol・relay-agent・shared-sim のテスト外出し | 17 | — |
| [s-831](../slices/code-hygiene/s-831-refactor-test-extract-host-audio-crates.md) | [#831](https://github.com/FRICK-ELDY/alchemy/issues/831) | host-server・audio・voice・補助クレートのテスト外出し | 12 | — |
| [s-832](../slices/code-hygiene/s-832-refactor-test-extract-client-app.md) | [#832](https://github.com/FRICK-ELDY/alchemy/issues/832) | client/app のテスト外出し | 11 | — |

### Wave 1: 大規模コアモジュール二層分割（11 スライス / 73 ファイル）

| スライス | Issue | 対象範囲 | 件数 | 依存 |
|:---|:---|:---|---:|:---|
| [s-833](../slices/code-hygiene/s-833-refactor-protocol-relay-500.md) | [#833](https://github.com/FRICK-ELDY/alchemy/issues/833) | protocol・relay-agent・wt-gateway の分割 | 7 | s-830 |
| [s-834](../slices/code-hygiene/s-834-refactor-shared-sim-scene-store-500.md) | [#834](https://github.com/FRICK-ELDY/alchemy/issues/834) | shared-sim/scene_store の分割 | 3 | s-830 |
| [s-835](../slices/code-hygiene/s-835-refactor-shared-sim-physics-ast-500.md) | [#835](https://github.com/FRICK-ELDY/alchemy/issues/835) | shared-sim の物理・Arena・DualAST・空間の分割 | 9 | s-830 |
| [s-836](../slices/code-hygiene/s-836-refactor-host-server-sim-loop-500.md) | [#836](https://github.com/FRICK-ELDY/alchemy/issues/836) | host-server の起動・ティック・エポック・メトリクスの分割 | 8 | s-831 |
| [s-837](../slices/code-hygiene/s-837-refactor-host-server-edit-token-500.md) | [#837](https://github.com/FRICK-ELDY/alchemy/issues/837) | host-server の編集・インベントリ・RoomToken の分割 | 10 | s-831 |
| [s-838](../slices/code-hygiene/s-838-refactor-app-scene-500.md) | [#838](https://github.com/FRICK-ELDY/alchemy/issues/838) | client/app/scene の分割 | 3 | s-832 |
| [s-839](../slices/code-hygiene/s-839-refactor-app-surface-desktop-500.md) | [#839](https://github.com/FRICK-ELDY/alchemy/issues/839) | client/app/surface/desktop の分割 | 5 | s-832 |
| [s-840](../slices/code-hygiene/s-840-refactor-app-surface-xr-500.md) | [#840](https://github.com/FRICK-ELDY/alchemy/issues/840) | client/app/surface/xr の分割 | 5 | s-832 |
| [s-841](../slices/code-hygiene/s-841-refactor-app-spatial-lens-500.md) | [#841](https://github.com/FRICK-ELDY/alchemy/issues/841) | client/app/spatial_lens の分割 | 7 | s-832 |
| [s-842](../slices/code-hygiene/s-842-refactor-app-system-ui-500.md) | [#842](https://github.com/FRICK-ELDY/alchemy/issues/842) | client/app/system_ui（Dash・layout・paint）の分割 | 10 | s-832 |
| [s-843](../slices/code-hygiene/s-843-refactor-app-bus-sync-500.md) | [#843](https://github.com/FRICK-ELDY/alchemy/issues/843) | client/app の bus・sync の分割 | 6 | s-832 |

### Wave 2: 残余・音声・支援クレート・Elixir サーバー（4 スライス / 36 ファイル）

| スライス | Issue | 対象範囲 | 件数 | 依存 |
|:---|:---|:---|---:|:---|
| [s-844](../slices/code-hygiene/s-844-refactor-app-core-modules-500.md) | [#844](https://github.com/FRICK-ELDY/alchemy/issues/844) | client/app 残余コア（host_supervisor・room・voice・mesh 等）の分割 | 10 | s-832 |
| [s-845](../slices/code-hygiene/s-845-refactor-audio-voice-crates-500.md) | [#845](https://github.com/FRICK-ELDY/alchemy/issues/845) | 音声・Voice クレート群の分割 | 9 | s-831 |
| [s-846](../slices/code-hygiene/s-846-refactor-client-support-crates-500.md) | [#846](https://github.com/FRICK-ELDY/alchemy/issues/846) | 支援クレート（ui-core・client-core・trust・ui-text・vcs-store・e2e-probe）の分割 | 7 | s-831 |
| [s-847](../slices/code-hygiene/s-847-refactor-elixir-servers-500.md) | [#847](https://github.com/FRICK-ELDY/alchemy/issues/847) | Elixir サーバー（world・assets・auth）の分割 | 10 | — |

---

## 共通分割ルール

1. **保証の単位で二層分割する**: フォルダ＝保証の単位（不変条件の境界）、ファイル＝その保証内の操作・ユースケース（500 行以下）。`utils.rs` / `helpers.rs` / `types.rs` / `errors.rs` のような種類別ファイルは作らない。
2. **Rust モジュール規約**: ディレクトリ形式は `foo/mod.rs` で統一する（`foo.rs` + `foo/` の混在禁止）。非リーフの `mod.rs` / `lib.rs` は配線専用。肥大化したユニットテストは `tests.rs` に外出しする。クレートルート（`main.rs` / `build.rs`）と `src/bin/*.rs` は `mod.rs` 化の対象外。
3. **Elixir モジュール規約**: 既存モジュールを公開ファサードとして維持し（`defdelegate` / 明示委譲）、呼び出し側と `router.ex` のルート URL を変更しない。`@moduledoc` / `@doc` / `@spec` を記述し、`mix format` を実行する。
4. **1 PR = 1 スライス（構造整理のみ）**: リファクタリング PR に機能変更・仕様変更を混ぜない。完了時に `check-pr-hygiene.sh` がエラーゼロであることを確認し、`status: done` と `Closes #<Issue番号>` で出荷する。

---

## 要判断（レビュー時の確認事項）

- **置き場所 `slices/code-hygiene/`**: [`roadmap/README.md`](../README.md) の「フォルダ＝主担当領域（届ける体験）」の例（`onboarding` / `world-editing` 等）に当てはまらない技術負債系の置き場。採用するなら README に位置づけを追記する、または既存領域へ寄せる。
- **テストファイルの行数**: `tests.rs` / `*_test.exs` は CI の判定対象外のため、本計画の完了後も 500 行を超えるものが残りうる（非保証）。

---

## 非保証（本計画全体）

- テストファイル（`tests.rs` / `*_test.exs`）自体の 500 行以下化
- 機能追加・バグ修正・パフォーマンス最適化（既存契約の維持に専念）
- 新規外部クレート・Hex パッケージの追加
- 認証・認可・署名検証・ライセンス境界の緩和

---

← [`README.md`](../README.md)
