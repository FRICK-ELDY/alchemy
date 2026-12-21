# Alchemy — 総合評価レポート（まとめ / 2026-12-22）

- **評価日**: 2026-12-22
- **種別**: 10回目（前回まとめ: [archive/2026-12-12](archive/2026-12-12/evaluation-2026-12-12.md)）
- **評価対象**: `main` `5054ae31`（#937 マージ直後）。前回 `460f83b` から **367 コミット**、PR #635〜#937（前回改善計画 P0〜P2、Web Guest / `wt-gateway` x0155〜x0169、AVBD 剛体ソルバー、500 行二層分割 s-830〜s-847、UIX Wave 1〜5、FlatBuffers `FrameDelta` s-897〜s-899、Formula 2 レーン SoA カーネル s-909〜s-914、ConeMesh / Dev Tool MVP s-926 / s-701 / s-720）
- **第1評価者**: [Claude Opus 5.5](opus/opus-evaluation-2026-12-22.md) — **+657 / -10 = +647**（前回 +588、**+59**）
- **第2評価者**: [第2系統（grok-4.7-high で代替実行）](gpt/gpt-evaluation-2026-12-22.md) — **+154 / -7 = +147**（前回 +107、**+40**）
- **まとめ採用**: **+171 / -13 = +158**（前回 +118、**+40**）
- **詳細統合**: [強み](specific-strengths-2026-12-22.md) · [弱み](specific-weaknesses-2026-12-22.md) · [提案](specific-proposals-2026-12-22.md) · [改善計画](improvement-plan-2026-12-22.md)

---

## ひとことで言うと

**前回まとめの弱点 13 件のうち 10 件が完全に閉じ、残り 3 件も大幅に進展した。前回改善計画 P0/P1 の全 6 項目が文面どおりコードへ入り、本番コードの 500 行超は 0 件、Windows 全件テストも 2,482 件すべて緑化、3 サービスの `mix hex.audit` も緑に回復した。さらにこの 10 日間で FlatBuffers `FrameDelta`（外側署名ゼロコピー）、Formula 2 レーン SoA/CSR カーネル（定常 tick 確保ゼロ）、AVBD 既定ソルバー、`wt-gateway` / Web Guest、UIX まで一気に到達した。一方、急拡大の裏で ① Formula の Ring 1 書込が編集 ACL・保護ロック・SoftLease を迂回する点（-2）、② 正本が `…/frame*` を 60Hz と書くのに実配信は `NET_HZ=30` のまま食い違う点（-2）、③ WAN ACL の `…/edit_log` 欠落・clippy `--all-targets` 45 件・ローカル Docker world 3 件失敗・`Auto update PR branches` 常時赤などの運用・境界ほつれが露呈した。**

---

## スコアの扱い（合意・相違・採用）

| | プラス | マイナス | 正味 | 前回正味 | 増減 |
|:---|---:|---:|---:|---:|---:|
| 第1（Opus 5.5） | +657 | -10 | **+647** | +588 | +59 |
| 第2（grok-4.7-high 代替） | +154 | -7 | **+147** | +107 | +40 |
| **まとめ採用** | **+171** | **-13** | **+158** | **+118** | **+40** |

### 合意と相違の整理

| 軸 | Opus 5.5 | 第2系統（grok-4.7-high 代替） | まとめの判断 |
|:---|:---|:---|:---|
| プラスの幅 | 継続据え置き + 新規 +56（計 +657） | 検証済み基盤 +154 | 第2系統 基盤（+154）＋ Opus 新規非重複（+17）＝ **+171** |
| 最大のマイナス | Formula Ring 1 ACL 迂回（-2） | Frame 周期の正本ずれ（60Hz vs 30Hz・-2） | **両者の union** を採用。いずれも独立に発見した重要論点 |
| Formula Ring 1 迂回 | -2（co-editor 付与時に顕在化） | -1（非保証記載あり） | 編集権限保証の迂回は構造的リスクが高いため **-2** を採用 |
| W9（Sheet/SimPatch 並走） | partial（-1） | closed（順序表・文書化済み） | 並走構造と引退期日が未解消のため **partial（-1）** を採用 |
| W2（保証表残ドリフト） | 変更履歴化＋古い記述（新規 -1） | W2 残件（partial -1） | 両者合意。**W10（-1）** として統合 |

---

> **注記（W2 / W10 の周期記述）**: 第1評価者（Opus）は `protocol.md` 等の 60Hz 表記を正本として扱い、`client.md` L49 の 30Hz を古い記述と判定した。実コード（`NET_HZ=30`）と照合すると 30Hz が実配信であり、`client.md` L49 の 30Hz は正しい。まとめでは「正本の 60Hz 表記を実配信へ合わせる」（W2）のみを残件とし、`client.md` の古い記述は XPBD / protobuf に限定した（W10）。

## ローカル CI・検証結果（2026-12-22）

| 対象 | 結果 | 備考 |
|:---|:---|:---|
| `protocol` `cargo test` | **PASS** | 226〜252 tests（失敗 0、`render_frame_pin_compat` 含む） |
| `relay-agent` `cargo test` | **PASS** | 55 tests（失敗 0） |
| `wt-gateway` `cargo test --features vector-harness` | **PASS** | 59 tests（失敗 0） |
| `client` `fmt` / `clippy --workspace` / `cargo deny` | **PASS** | ただし `--all-targets` はテスト 45 件エラー（W5） |
| `client` `cargo test --workspace`（Windows ローカル） | **PASS** | **2,482 passed / 0 failed / 2 ignored**（前回 6 件失敗から完全緑化） |
| `auth` / `assets` Docker CI（`hex.audit` 含む） | **PASS** | auth 205 / assets 261、0 failures |
| `world` Docker CI（`hex.audit` 含む） | **FAIL（3 件）** | `hex.audit` は緑。`WebGuestStaticTest` 3 件が Docker 未マウントの `client/` パス参照で失敗（W6）。GitHub Actions は緑 |
| GitHub Actions（`main`） | **製品 CI 緑 / 1 本赤** | Rust / Protocol / World / Assets / E2E / WT Compose / Daily Deps Audit は PASS。`Auto update PR branches` のみ `UPDATE_BRANCH_TOKEN` 未設定で常時 FAIL（W11） |

---

## 前回からの変化（回帰判定 A：まとめ W1〜W13）

| # | 前回まとめの弱点（点） | Opus | 第2系統 | まとめ判定 |
|:---:|:---|:---:|:---:|:---|
| W1 | S24 `RenderFrame` 署名互換・`PROTOCOL_PIN` 未更新（-3） | closed | closed | **closed**（`0.30.0-s899`、前ピン拒否＋golden CI 固定） |
| W2 | `architecture/` 未更新（-3） | closed（別 -1） | partial（-1） | **partial（-1 → 当日 W10）**（119 コミット＋PR 衛生 CI で未更新は解消。変更履歴化・残ドリフト・`wt-gateway.md` 欠落が残件） |
| W3 | S25 破壊的 Save の件数しきい値（-2） | closed | closed | **closed**（`verify_ripple(:save)`＋`DefaultRippleEngine` 権限化） |
| W4 | snapshot queryable 無キャッシュ・無制限（-2） | closed | closed | **closed**（tip キャッシュ＋ロック外 COW＋トークンバケット） |
| W5 | `system_ui` 分割後の肥大移転・Dash 境界（-2） | closed | closed | **closed**（本番 500 行超 0 件＋CI ゲート＋`DashState` 分離） |
| W6 | `decimal` / `hpax` の `hex.audit` 赤（-1） | closed | closed | **closed**（3 サービス緑＋日次監査ジョブ新設） |
| W7 | handover の `op_chain_hash` 照合・Planned fail-open（-1） | closed | closed | **closed**（env 検疫・fail-closed・CrashPromote 候補選択結線） |
| W8 | `operator_prefs` Windows 6 件失敗（-1） | closed | closed | **closed**（thread-local 注入化、Windows 2,482 件全 PASS） |
| W9 | Sheet → Arena と SimPatch の並走（-1） | partial（-1） | closed | **partial（-1 → 当日 W7）**（順序表・文書は整備。並走構造と引退期日が残件） |
| W10 | `allow(dead_code)` 倍増（-1） | partial（-1） | partial（-1） | **partial（-1 → 当日 W8）**（120 → 109 件。未分類と本番抑制が残件） |
| W11 | S28 Hierarchy フィルタ / EntityId 未配線（-1） | closed | closed | **closed**（検索 UI 結線、EntityId は host 採番を文書化） |
| W12 | 通報証拠の DB 同時喪失（-1） | closed | closed | **closed**（PUT 前 `put_pending` 墓標＋失敗時 PUT 拒否） |
| W13 | overlay 脱スポーン打切り後の追跡（-1） | closed | closed | **closed**（`OverlayResyncTracker` と専用メトリクス） |

**集計（前回まとめ 13 件）: closed 10 / partial 3 / open 0 / superseded 0**
**基準回帰 B**: 前回から `evaluation.mdc` の採点基準・観点に変更はなく該当なし。

---

## 次にやるべきこと（トップ5）

詳細は [improvement-plan-2026-12-22.md](improvement-plan-2026-12-22.md)。

1. **Formula / Dual-AST Ring 1 書込の編集 ACL 統合（W1・-2）** — Formula 書込アクター権限で保護ロック・サブツリー ACL・SoftLease・`ContextRadialRoot` 本人限定を通し、否定系テストを固定（co-editor 本番付与の前提条件）
2. **Frame 配信周期の正本とコードの一致（W2・-2）** — `protocol.md` / `07_protocol.md` / `trust-boundary.md` の「60Hz 配信」を実態（物理 60Hz・配信 30Hz）へ合わせるか、本当に 60Hz 配信へ引き上げるかを決定・同期
3. **WAN ACL への `…/edit_log` 追加と E2E 固定（W3・-1）** — `config.wan*.json5` に `…/edit_log` を許可し、増分 catchup が WAN で機能することを検証
4. **ローカル CI（world Docker）と clippy `--all-targets`・Auto update CI の緑化（W5・W6・W11・計 -3）** — `world-server/docker-compose.yml` へ `client/web-guest/static/public` を ro マウント、テスト clippy 45 件解消＋ゲート化、`UPDATE_BRANCH_TOKEN` 設定または skip 化
5. **保証表の可読性回復と `wt-gateway.md` 新設・並走引退条件の明文化（W7・W8・W9・W10）** — 保証表からスライス経緯を分離、`client.md` の古い記述修正、並走系統（`system_ui`/UIX、Sheet/SimPatch）の引退期日設定
