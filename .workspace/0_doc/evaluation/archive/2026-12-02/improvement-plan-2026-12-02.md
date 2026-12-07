# Alchemy — 改善提案書（まとめ / 2026-12-02）

> 根拠: [specific-weaknesses-2026-12-02.md](specific-weaknesses-2026-12-02.md)  
> 前回計画: [archive/2026-11-18/improvement-plan-2026-11-18.md](archive/2026-11-18/improvement-plan-2026-11-18.md)  
> 方針メモ: [host-verifier-abandon-redesign.md](../../roadmap/memo/host-verifier-abandon-redesign.md) · [host-handover-no-rejoin.md](../../roadmap/memo/host-handover-no-rejoin.md)  
> 品質本線: [scene_store_sim_arena.md](../../roadmap/scene_store_sim_arena.md)  
> 規模本線: [spatial_interest.md](../../roadmap/spatial_interest.md)

> 目的: 採用マイナス ~-16 を潰し、正味 ~+144 を押し上げる。

---

## 方針

1. **資格情報経路を先に閉じる** — XR キーボードの `SendInput` は体験機能より危険面が勝つ
2. **kick を「書いたら閉じた」にしない** — deny+rotate に active-host revoke を原子化して乗せる
3. **Scene Store の破壊操作にも Reparent と同じ補償規律** — despawn の例外を消す
4. **outbox は設計を活かし配送ループだけ直す** — タイマー増殖は数行の欠陥
5. **B 案を正本へ落とす** — メモの断念を overview / Verifier 名・trust-boundary に反映
6. **衛生は小さく早く** — CI volume 横展開・lod/edit E2E・coordinator 分割・4 系統の期日

前回計画の P0〜P2 大半はコードで閉じた。残件（lod/edit E2E partial・coordinator 肥大）と新規をこの版に載せ替える。

---

## P0 — 今すぐ（資格情報・権限・整合・タイマー）

| ID | 項目 | 根拠 | 作業イメージ | 完了条件 |
|:---|:---|:---|:---|:---|
| P0-1 | XR キーボード前景確認 + 秘密欄の直接入力 | -3 | `SendInput` 前に `GetForegroundWindow()==hwnd`。不一致なら注入破棄+UI 通知。パスワード欄は IME を通さず `on_text_input` | 前景不一致で注入しない純関数テスト。パスワードが IME 経路に入らない否定系 |
| P0-2 | kick × active-host 原子 revoke | -2 | kick CAS で target==active なら dormant・lease/claim clear・overlay clear。`renew_host_lease` / host-token 門番に deny | kick 直後 heartbeat 403。owner が即 takeover 可能な否定系 |
| P0-3 | despawn preflight / 補償 | -2 | sparse trash を副作用前に検証、または失敗時に physics/overlay を逆順補償 | `NoteLiveDespawn::Failed` 後に SceneStore と EpochSheet の存在集合が一致 |
| P0-4 | Dispatcher タイマー 1 本化 | -2 | kick は別メッセージ、または `cancel_timer` 後に再予約。滞留メトリクス | kick 100 回後もタイマー 1 本。pending/attempts を loopback に出す |

---

## P1 — 方針文書・検証網・CI

| ID | 項目 | 根拠 | 作業イメージ | 完了条件 |
|:---|:---|:---|:---|:---|
| P1-1 | overview / Verifier を B 案へ | -2 | Spot-Check 文言削除または「追わない」。`AuditEngine` を波及検証名へ。trust-boundary 三層表 | overview とコードの保証文が「ライブ正当性を保証しない」で一致 |
| P1-2 | lod / edit runtime E2E + ACL CI 配線 | -1 | trust-probe に lod 正系/否定系・guest edit 到達/偽 Commit 破棄。`check-wan-acl-e2e-coverage.sh` を e2e workflow から呼ぶ | CI で突合が走らないと赤。lod/edit に `need_tag` |
| P1-3 | auth / world CI 専用 volume | -1 | assets と同様 `alchemy-ci-{auth,world}-{deps,build}` + `mix clean --deps` | **完了（x0114）** — `ci.sh all` を開発コンテナ並走でも初回緑 |
| P1-4 | trust-boundary に kick / outbox 行 | -1 | world: deny+rotate（x0105）・active-host revoke（x010e）。auth: relation outbox（x00d7）+ Dispatcher 1 本（x0111） | **完了（x0115）** — x010a と同型の kick / outbox 行 |

---

## P2 — 移行期・分割

| ID | 項目 | 根拠 | 作業イメージ | 完了条件 |
|:---|:---|:---|:---|:---|
| P2-1 | EpochSheet 引退条件 / sim_pages 削除期日 / SimArena Ring3 化スライス | -1 | `scene_store_sim_arena.md` に期日。Sheet→Arena 写しコストを別カウンタ | **完了（x0116）** — §9 期日・引退条件・x0117–x0119 planned + `alchemy_host_sheet_arena_sync_*` |
| P2-2 | system_ui / desktop の入力経路切り出し、dash/network 次段分割 | -1 | `keyboard_sink` / `ime` / `focus`、network subscription/coordinator | **完了（x011a）** — `system_ui/{keyboard_sink,ime,focus}` + `desktop/ime_flow`；dash `{state,chrome,home}`；network_worker `{types,coordinator}` + frame interest `subscription` |
| P2-3 | overlay empty 短絡でも stride 天井回復できる経路の確認 | residual | empty+empty 短絡で rev が残る境界（検証メモ） | **完了（x011b）** — 空 overlay×天井で空 Save は rev 不変；scene CAS / 非空 Save で rev→0→handover 成功 |

---

## P3 — アーキテクチャ（スライス推奨）

| ID | 項目 | 備考 |
|:---|:---|:---|
| P3-1 | セッション追い出し（host レーン）・Permissions UI | B 案モデレーション |
| P3-2 | 計画 handover 無 Rejoin | memo 阻害 5 点 |
| P3-3 | client mute/block・システム UI 非偽装保証表 | B 案自衛 |
| P3-4 | Spatial VCS clone/Cert 鍵履歴 | 提案 |
| P3-5 | S2S 連合 / billing / market / Relay QoS | 目標・未設置 |
| P3-6 | Dual-AST / Wake / OSC / LOD ビルド / audio | 目標・減点しない |
| P3-7 | 署名付き installer / SBOM | SendInput 後の配布 trust |
| P3-8 | Spatial Interest 深化（AOI snapshot・規模 gate） | 規模本線 |

---

## 前回計画のクローズ状況（要約）

| 前回帯 | 状態 |
|:---|:---|
| P0-1 social revoke | **完了**（x00d7）。タイマー増殖は本版 P0-4 |
| P0-2 LBVH O(n)+refit | **完了**（x00d8） |
| P0-3 assets RL | **完了**（x00d9） |
| P1-1 Epoch clone | **完了**（x0106） |
| P1-2 kick deny | **完了**（x0105）。active host は本版 P0-2 |
| P1-3 cell 回復 | **完了**（x0107） |
| P1-4 新ワイヤ E2E | **部分完了** — 本版 P1-2 |
| P2-1〜P2-6 | **完了**（scene/save・overlay・assets CI・分割・smoke・trust 4行）。分割残は本版 P2-2。trust kick/outbox 追随は **P1-4 / x0115 完了** |

---

## 推奨スライス順

1. **XR キーボード前景確認**（P0-1）— 資格情報
2. **kick × active-host 原子 revoke**（P0-2）— メモの回避柱を立てる
3. **despawn 補償**（P0-3）+ **Dispatcher 1 本化**（P0-4）— 並走可
4. **B 案を overview/Verifier/trust-boundary へ**（P1-1 / P1-4）
5. **lod/edit E2E + auth/world CI volume**（P1-2 / P1-3）
6. **P2 移行期・分割** — 品質本線と混同しない
7. **P3** — handover 無 Rejoin・mute/block・VCS・配布

スライス完了条件に必ず含める:

- **新しい保証は否定系（単体＋可能な範囲で E2E）で確認**
- **保証表・trust-boundary・非保証欄とコードが一致**
- **新しい Zenoh キー族・HTTP 門番・IPC を足す／変えるとき、完了条件に trust-boundary.md の該当行**
- **「closed」は既定で走る経路について言う**
- **Spot-Check / ライブ計算正当性を OSS 正本で約束しない（B 案）**
- **規模 CCU 宣言は [`spatial_interest.md`](../../roadmap/spatial_interest.md) のゲートに従う**
