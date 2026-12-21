# Alchemy — 総合評価レポート（まとめ / 2026-12-12）

- **評価日**: 2026-12-12
- **種別**: 9回目（前回まとめ: [archive/2026-12-07](archive/2026-12-07/evaluation-2026-12-07.md)）
- **評価対象**: `main` `460f83b`（#634 マージ直後）。前回 `85d06e2` から **243 コミット**、PR 45 本（#590〜#634：R0〜R1 描画、S1〜S28 共同創作基盤、x0154 Phase 2a〜2c 音声 E2E、前回改善計画 P1/P2）
- **第1評価者**: [Claude Opus 5.5](opus/opus-evaluation-2026-12-12.md) — **+601 / -13 = +588**（前回 +546、**+42**）
- **第2評価者**: [GPT-6.2 Sol](gpt/gpt-evaluation-2026-12-12.md) — **+117 / -10 = +107**（前回 +83、**+24**）
- **まとめ採用**: **+138 / -20 = +118**（前回 +107、**+11**）
- **詳細統合**: [強み](specific-strengths-2026-12-12.md) · [弱み](specific-weaknesses-2026-12-12.md) · [提案](specific-proposals-2026-12-12.md) · [改善計画](improvement-plan-2026-12-12.md)

---

## ひとことで言うと

**前回まとめの弱点 12 件のうち 8 件が完全に閉じ、残りも大幅に進展した。さらにこの 5 日間で Dual-AST Kernel（Ring 1/2 型分離）、32B CAS 選択的 Undo、単一ロック下の co-editor RBAC/サブツリー ACL、PBS/Toon 描画と動的 Uniform プール、`client-core` の wasm32 CI ゲートまで一気に到達した。一方、2 日で 40 本超の PR をマージした速度の反動として、① S24 の `RenderFrame` 拡張が `PROTOCOL_PIN` 未更新のまま署名互換を壊している点（-3）、② S1〜S28 が `architecture/` の保証表・信頼境界表を 1 行も更新していない点（-3）、③ snapshot queryable の無キャッシュ・無制限全量構築（-2）と S25 破壊的 Save の件数しきい値（-2）が露呈した。**

---

## スコアの扱い（合意・相違・採用）

| | プラス | マイナス | 正味 | 前回正味 | 増減 |
|:---|---:|---:|---:|---:|---:|
| 第1（Opus 5.5） | +601 | -13 | **+588** | +546 | +42 |
| 第2（GPT-6.2 Sol） | +117 | -10 | **+107** | +83 | +24 |
| **まとめ採用** | **+138** | **-20** | **+118** | **+107** | **+11** |

### 合意と相違の整理

| 軸 | Opus 5.5 | GPT-6.2 Sol | まとめの判断 |
|:---|:---|:---|:---|
| プラスの幅 | 継続据え置き + 新規 +48（計 +601） | 検証済み基盤 +117 | GPT 基盤（+117）＋ Opus 新規非重複（+21）＝ **+138** |
| 最大のマイナス | `architecture/` 未更新（-3）・Save しきい値（-2）・snapshot 増幅（-2） | S24 `RenderFrame` 署名非互換（-3）・依存監査失敗（-2） | **両者の union** を採用。互いに別の死角を突いており補完性が高い |
| 依存監査（`decimal`/`hpax`） | guardrails 上「人に回す」ため減点せず記録 | 3 サービス失敗・main 赤のため -2 | 前回 W4 と同じく中間値 **-1** を採用（更新は人に回す） |
| W2 / W11 の残件 | 現行対策で closed | 同時障害・打切り後の追跡不足で partial（-1） | 残件の根拠が明確なため **partial（-1）** を採用 |

---

## ローカル CI・検証結果（2026-12-12）

| 対象 | 結果 | 備考 |
|:---|:---|:---|
| `protocol` `cargo test` | **PASS** | 188 tests（失敗 0） |
| `relay-agent` `cargo test` | **PASS** | 46 tests（OpenSSL 3.5.9 で起動時版ゲート通過） |
| `client` `fmt` / `clippy` / `cargo deny` / `build` | **PASS** | `CARGO_TARGET_DIR=client/target` 指定 |
| `client` `cargo test --workspace`（Windows ローカル） | **FAIL（6 件）** | **コード起因（W8）**。`operator_prefs` のグローバル `REMEMBER_CLEAR_EPOCH` 競合＋Mutex poison。GitHub Actions（Ubuntu）は PASS |
| `auth` / `world` / `assets` `mix hex.audit` | **FAIL** | **依存起因（W6）**。`decimal 3.2.0` / `hpax 1.1.0` の MEDIUM 4 勧告。`main` の World CI も赤 |
| `auth` / `world` / `assets` テスト（`hex.audit` 除外診断） | **PASS** | auth 200 / world 450（音声ベクタ含む）/ assets 261、すべて 0 failures |
| `shared/alchemy_*`・prod compose config | **PASS** | auth_client 18 / client_ip 9 / rate_limit 7 |
| GitHub Actions（`main`） | **一部赤** | Rust CI・E2E Compose・wasm32 は #633 で PASS。World Server CI のみ #630 以降 `hex.audit` で FAIL |

---

## 前回からの変化（回帰判定 A：まとめ W1〜W12）

| # | 前回まとめの弱点（点） | Opus | GPT | まとめ判定 |
|:---:|:---|:---:|:---:|:---|
| W1 | Custom 接続の平文既定（-2） | closed | closed | **closed**（TLS 既定＋ループバック/LAN 許可リスト） |
| W2 | 通報証拠の削除再試行（-2） | closed | partial（-1） | **partial（-1 → 当日 W12）**（tombstone 導入済み。DB 同時喪失のみ残件） |
| W3 | OpenSSL 3.4+ の実行時互換（-2） | closed | closed | **closed**（起動時検査 `ensure_supported` で fail-closed） |
| W4 | 固定 Ash の `hex.audit` 赤（-1） | closed | closed | **closed**（Ash 3.40.1 化。当日は別依存 `decimal`/`hpax` を W6 として新規計上） |
| W5 | world 音声 fixture のローカル CI 失敗（-1） | closed | closed | **closed**（compose ro マウント＋world 450 tests PASS） |
| W6 | `system_ui/mod.rs` と Dash 状態集中（-1） | superseded（-2） | partial（-1） | **superseded（-2 → 当日 W5）**（`system_ui/mod.rs` は縮小したが他ファイルへ肥大移転） |
| W7 | 状態表現の並走（-1） | open（-1） | partial（-1） | **open（-1 → 当日 W9）**（Sheet→Arena 写し＋SimPatch の二重経路） |
| W8 | 現行地図に音声帯が無い（-1） | closed | closed | **closed**（音声帯反映。S1〜S28 未反映は W2 として新規計上） |
| W9 | 保証表の非保証ずれ（-1） | superseded（-3） | closed | **superseded（-3 → 当日 W2）**（前回分は修正されたが S1〜S28 分が大きく乖離） |
| W10 | CAS 読取障害の 404/503 混同（-1） | closed | closed | **closed**（503 + `Retry-After` + 専用メトリクス） |
| W11 | オーバーレイ脱スポーン後の収束（-1） | closed | partial（-1） | **partial（-1 → 当日 W13）**（再 GET・再投影済み。打切り後の追跡のみ残件） |
| W12 | 前提ツール記載（-1） | closed | closed | **closed**（README / `wsl-setup.sh` / CI 反映） |

**集計（前回まとめ 12 件）: closed 8 / partial 2 / open 1 / superseded 2**（※ W4 は旧 Ash として closed、別依存を W6 に新規計上；W9 は前回分解消のうえ S1〜S28 分を W2 へ統合）
**基準回帰 B**: 前回から `evaluation.mdc` の採点基準・観点に変更はなく該当なし。

---

## 次にやるべきこと（トップ5）

詳細は [improvement-plan-2026-12-12.md](improvement-plan-2026-12-12.md)。

1. **S24 `RenderFrame` 署名互換の修復（W1・-3）** — `PROTOCOL_PIN` 更新またはドメイン版管理と、異版ペア検証 CI の追加（署名は緩めない）
2. **`architecture/` 保証表・信頼境界表・現行地図の S28 同期（W2・-3）** — `trust-boundary.md` への編集 op × 権限表追加、PR テンプレートでの再発防止
3. **snapshot queryable の COW キャッシュ化とレート制限（W4・-2）** — `scene_rev` キーの封緘済みキャッシュ・ロック外構築・`session_pub` 抑制
4. **S25 破壊的 Save 拒否の権限ベース化と `verify_ripple/3` 経由化（W3・-2）** — 件数しきい値を廃し、正規フック経由＋保証表明記
5. **ローカル CI 緑化と依存監査対応（W8・W6）** — `operator_prefs` epoch 注入化で Windows 6 件失敗を解消、`decimal`/`hpax` を到達可能性メモ付きで人の承認へ回す
