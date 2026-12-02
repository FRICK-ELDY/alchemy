# Alchemy — 総合評価レポート（まとめ / 2026-12-02）

- **評価日**: 2026-12-02
- **種別**: 7回目（前回まとめ: [archive/2026-11-18](archive/2026-11-18/evaluation-2026-11-18.md)）
- **評価対象**: `main` @ `1e4937e`（PR #377 直後）。前回 `57ca452` から **206 コミット**（x00d7〜x010c、Scene Store×Sim Arena、Feel/Edit UI、#305〜#330、host Spot-Check 断念メモ）
- **第1評価者**: [Claude Opus 5.5](opus/opus-evaluation-2026-12-02.md) — **+504 / -12 = +492**
- **第2評価者**: [GPT-5.6 Sol](gpt/gpt-evaluation-2026-12-02.md) — **+96 / -8 = +88**
- **詳細統合**: [強み](specific-strengths-2026-12-02.md) · [弱み](specific-weaknesses-2026-12-02.md) · [提案](specific-proposals-2026-12-02.md) · [改善計画](improvement-plan-2026-12-02.md)

---

## ひとことで言うと

**前回の改善計画はほぼコードに落ちた。次の穴は、XR キーボードの資格情報経路、kick×active-host の原子化、despawn の複数面整合、outbox タイマー、そして Spot-Check 断念後の文書期待である。**

---

## スコアの扱い（合意・相違・採用）

| | プラス | マイナス | 正味 |
|:---|---:|---:|---:|
| 第1（Opus） | +504 | -12 | **+492** |
| 第2（GPT） | +96 | -8 | **+88** |
| **まとめ採用（概算）** | **~+160** | **~-16** | **~+144** |
| 前回まとめ採用 | ~+150 | ~-18 | **~+132** |

### なぜ差が出たか

| 軸 | Opus | GPT | まとめの判断 |
|:---|:---|:---|:---|
| プラスの幅 | 継続再掲込み +504 | 検証境界に絞る +96 | 合意コア＋今回閉鎖。主指標は**旧穴閉鎖と新穴** |
| マイナスの焦点 | XR SendInput -3・Dispatcher -2・lease/CI/文書 | kick×host -2・Verifier 文書 -2・despawn -2 | **両方採用（厳しめ側）** |
| 姿勢 | 「計画は落ちた。体験端と配送タイマーが新しい」 | 「closed を過大解釈せず、権限残留と SSoT 割れを厳しく」 | **両立** |

採用正味 **約 +144**（前回約 +132）は、旧 P0/P1 閉鎖の伸びから、新 P0（資格情報・kick×host・despawn・タイマー・文書期待）の減点を差し引いた結果。

---

## ローカル CI（双方＋親エージェント追試）

| ターゲット | Opus | GPT | まとめ |
|:---|:---|:---|:---|
| client workspace | PASS（1113） | PASS（1113） | **PASS** |
| protocol | PASS（125） | PASS | **PASS** |
| relay-agent | PASS（32） | PASS | **PASS** |
| auth | 初回 FAIL → 順次 PASS（143） | PASS（143） | **PASS（volume 競合を弱点 -1）** |
| world | 初回 FAIL → 順次 PASS（250） | PASS（250） | **PASS（同上）** |
| assets | PASS（249） | PASS（249） | **PASS（初回から緑）** |
| shared/alchemy_* | PASS（30） | 未実行（静的） | **PASS（親が確認）** |
| prod compose config | PASS | — | **PASS** |
| `ci.sh all` 一発 | FAIL（auth/world 並列） | — | **順次なら全緑相当** |
| Compose E2E / WAN 実機 / fuzz | 未実行 | 未実行 | **定義あり・本評価では未実行** |

auth/world の初回失敗は開発用 named volume 共有＋並行コンテナが原因。テスト本体の失敗は 0。assets の x010b パターンが横展開されていない点を DX -1 とした。

---

## ブロック別講評（統合）

| ブロック | 採用読み | 合意 |
|:---|:---|:---|
| auth-server | outbox で revoke 完了。Dispatcher タイマーが新穴 | 合意 |
| assets-server | RL + PushGate で前回弱点閉鎖。当日マイナスなし | 合意 |
| world-server | kick deny 優秀。active host 残留と Verifier 文書が穴 | 合意（点数は GPT 厳しめ） |
| protocol | 安定。lod/edit runtime E2E が残 | 合意 |
| shared-sim | LBVH/SceneStore/Arena で大幅伸長。4 系統並走は保守コスト | 合意 |
| host-server | Interest/edit 成熟。despawn 補償が欠ける | 合意（-2 採用） |
| client/app | ui-core 良い。XR SendInput が最大の新穴 | Opus 発見を採用 |
| launcher | 退役・対象外 | 合意 |
| zenoh/relay/edge | 健全 | 合意 |
| 横断 | 評価駆動継続。CI volume・trust-boundary 追随が遅い | 合意 |

---

## 前回からの変化（解決確認）

| 前回弱点（まとめ） | 今回 |
|:---|:---|
| social revoke 不完全（unfollow・推移・outbox） | **closed** — x00d7（タイマー増殖は新規 -2） |
| kick 拒否リスト無し | **closed** — x0105（active host lease は新規 -2） |
| LBVH O(n²) | **closed** — x00d8 |
| assets HTTP RL 無し | **closed** — x00d9 |
| 既定 Epoch sheet clone | **closed** — x0106 |
| cell 配信の回復無し | **closed** — x0107 |
| 新ワイヤ E2E 無し | **partial** — cell/sim_state/SpawnTicket closed。lod/edit・ACL CI 残 → **-1** |
| scene/save RL 抜け | **closed** |
| overlay revision 時限上限 | **closed** — x0109 |
| assets CI volume | **closed** — x010b（auth/world 横展開不足は新規 -1） |
| dash/host 分割・smoke・trust-boundary | **partial** — host/smoke/4行 closed。coordinator 再肥大・kick/outbox 行欠落 → **-1** 帯 |

**集計（まとめ 主要行）: closed 9 / partial 2 / open 0 / superseded 0**  
（Opus: closed 9 / partial 2。GPT: closed 11 / partial 2 ※自系統カウント差）

---

## 相違の明示と採用判断

| 項目 | Opus | GPT | 採用 |
|:---|:---|:---|:---|
| XR SendInput 資格情報 | -3 | — | **-3** |
| kick×active host | -1 | -2 | **-2** |
| despawn Scene Store 分岐 | -1 | -2 | **-2** |
| Dispatcher タイマー増殖 | -2 | — | **-2** |
| Verifier/overview 不一致 | （メモを +） | -2 | **-2** |
| lod/edit E2E | -1 | -1 | **-1** |
| coordinator 肥大 | -1 | -1 | **-1** |
| 4 系統状態並走 | -1 | — | **-1** |
| auth/world CI volume | -1 | — | **-1** |
| trust-boundary kick/outbox | -1 | — | **-1** |
| 自己改善 / 評価駆動 | +4 帯 | +4 帯 | **+4** |

独立評価として、Opus=体験端の資格情報と配送タイマー、GPT=権限残留・SSoT 割れ・文書期待、を相互補完した。

---

## 同種 OSS 比較（統合）

| 軸 | 比較 | 所見 |
|:---|:---|:---|
| 信頼モデル | Resonite / VRChat | B 案で実態に並んだ。出所署名と永続境界は厳密。Spot-Check 期待の文書が残るのが弱い |
| モデレーション | VRChat ban / Matrix Remove | deny+rotate で Remove 相当。active host 即時降格が未 |
| S2S 通知 | Transactional Outbox | 定石どおり。タイマー管理だけ劣る |
| 物理 | Rapier/parry | O(n)+refit で並んだ |
| 編集 | Kleppmann / Resonite Slot | Scene Store は小さいが筋が良い。despawn 補償が穴 |
| UI / IME | egui / winit | 層分けは良い。OS SendInput 依存は安全性で劣る |
| 流量制御 | Phoenix+Hammer | 3 サービスとも操作別 RL。水準以上 |

---

## 次にやるべきこと（トップ5）

詳細は [improvement-plan-2026-12-02.md](improvement-plan-2026-12-02.md)。

1. **XR キーボード**: 前景 HWND 確認 + パスワード欄は IME 非経由
2. **kick と active-host revoke を 1 CAS** + `renew_host_lease` の deny
3. **despawn を preflight / 補償**で Scene Store と物理を一致
4. **Dispatcher タイマーを 1 本に固定** + outbox メトリクス
5. **overview/Verifier を B 案へ更新** + lod/edit E2E + auth/world CI volume + trust-boundary 行

---

## 評価の前提

- 旧 Elixir 権威実行前提は未使用
- 目標のみ（billing/market・Dual-AST・OSC・Wake・0秒 handover 等）は減点せず提案/対象外
- Proprietary（pgvector 閾値等）を OSS に求めていない
- 各評価者は相手文書を読んでいない。まとめは双方詳細を読み、合意・相違・採用を明示した
- improvement-plan の「closed」注記は信じず、双方がコード再読で回帰判定した
