# Alchemy — マイナス点統合一覧（まとめ / 2026-12-02）

> 根拠: [Opus](opus/opus-specific-weaknesses-2026-12-02.md) · [GPT](gpt/gpt-specific-weaknesses-2026-12-02.md)  
> 採用ルール: 双方合意は折衷または厳しめ側、片方発見の実害は採用。前回まとめ（[archive/2026-11-18](archive/2026-11-18/specific-weaknesses-2026-11-18.md)）で **closed** と確認された項目は載せない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 軽微な改善余地 |
| -2 | 重要な機能・設計の欠如 |
| -3 | バグ・クラッシュ・性能劣化・資格情報漏えいを起こしうる明確な欠陥 |
| -4 | 価値命題を損なう重大な欠如 |
| -5 | 根幹を揺るがす致命的欠陥 |

| 採用合計（概算） | **-16** |

---

## P0 — 資格情報・権限・整合の新穴

### client/app — XR キーボード

- **XR 公式仮想キーボードが、パスワードを含む全入力を前景ウィンドウ未確認のまま `SendInput` する** `-3`（Opus -3）
  > `vr_keyboard_enabled` 時、パスワード欄も含め文字・Enter をすべて `pending_ime_injects` → `SendInput` へ回す。`focus_window()` は best-effort で、`GetForegroundWindow()` 一致確認が無い。HMD 装着中に他アプリが前景だと平文パスワードと Enter がそちらへ届く。
  > 採用: **-3**
  > 対象ファイル: `client/app/src/system_ui/mod.rs`, `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/desktop/ime_bridge_win.rs`

### world-server — kick × active host

- **kick 後も active host の既発行能力（lease 更新・host-token HTTP）が残る** `-2`（GPT -2 / Opus -1）
  > `denied_subs` + epoch rotate は join/takeover/handover を塞ぐが、`active_host_sub` / lease はクリアされず、`renew_host_lease` も deny を見ない。悪意委譲 host を kick しても Token/lease TTL まで操作継続でき、他者の takeover も阻まれる。
  > 採用: **-2**（厳しめ側 GPT。Opus の「誰もホストできない」窓を包含）
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`, `world-server/lib/world/rooms/lease.ex`

### client/host-server — despawn 整合

- **despawn 失敗時に physics/overlay と Scene Store が分岐する** `-2`（GPT -2 / Opus -1）
  > Reparent/SetField は失敗時ロールバックがある一方、despawn は sparse/trash 失敗でも既適用の物理・overlay DELETE を戻さない。非保証欄に明記あるが既定経路の SSoT 割れ。
  > 採用: **-2**
  > 対象ファイル: `client/host-server/src/live_edit.rs`, `client/host-server/src/host_loop.rs`

### auth-server — outbox Dispatcher

- **relation outbox の Dispatcher が `kick/0` のたびに 1 秒周期のポーリング連鎖を増やす** `-2`（Opus -2）
  > durable outbox 自体は closed。`handle_info(:drain)` が無条件で次タイマーを予約し、social 後の `kick/0` も同じ `:drain` を送るため連鎖が増殖。DB 負荷がソーシャル操作累計に比例。
  > 採用: **-2**
  > 対象ファイル: `auth-server/lib/auth/world_notify/dispatcher.ex`

### architecture — Verifier 期待

- **Spot-Check 断念後も overview / Verifier API が旧保証を示す** `-2`（GPT -2）
  > メモは B 案（ライブは host 信頼・波及は world 検証）だが、overview は抜き打ち監査・Token 剥奪を描き、`AuditEngine.spot_check/4` 名が残る。誤ったセキュリティ期待を生む三者不一致。
  > 採用: **-2**（Opus はメモの誠実さを加点側で扱い減点せず。文書正本の不一致は実害として採用）
  > 対象ファイル: `.workspace/0_doc/architecture/overview.md`, `world-server/lib/world/verifier.ex`, `world-server/lib/world/verifier/audit_engine.ex`

---

## P1 — 検証穴・移行期・衛生

- **新ワイヤ E2E は cell / sim_state / SpawnTicket までで、lod / edit の runtime と ACL 突合の CI 配線が無い** `-1`（双方 -1）
  > 採用: **-1**
  > 対象ファイル: `.scripts/check-wan-acl-e2e-coverage.sh`, `client/trust/src/bin/trust-probe.rs`

- **抽出後も主要 coordinator が肥大（dash / system_ui / desktop / sim / network_worker）** `-1`（双方 -1）
  > 採用: **-1**（Opus の system_ui/desktop 再肥大と GPT の dash/sim/network を一つの衛生帯に圧縮）
  > 対象ファイル: `client/app/src/system_ui/`, `client/host-server/src/sim/mod.rs`, `client/host-server/src/network_worker/mod.rs`

- **状態表現が EpochSheet・SimArena・sim_pages・SceneStore の 4 系統並走で、SimArena は毎 tick 写しのみ** `-1`（Opus -1）
  > 採用: **-1**
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`, `client/shared-sim/src/sim_arena/`

- **auth / world ローカル CI が開発用 named volume を共有し、並行時に初回 FAIL する** `-1`（Opus -1）
  > assets の x010b 横展開が無い。当日 `ci.sh all` で再現、順次単独では全緑。
  > 採用: **-1**
  > 対象ファイル: `.scripts/ci.sh`, `auth-server/docker-compose.yml`, `world-server/docker-compose.yml`

- **trust-boundary に kick / denied / relation outbox 行が無い** `-1`（Opus -1）
  > 採用: **-1**
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`

---

## スコア感（採用マイナス）

| 帯 | 点数 |
|:---|---:|
| P0 資格情報・権限・整合・方針 | ≈ -11 |
| P1 検証穴・移行・衛生 | ≈ -5 |
| **合計概算** | **≈ -16** |

前回まとめ採用マイナス ≈ -18 から、旧 P0/P1（revoke・LBVH・assets RL・Epoch clone・cell 回復・scene/save・overlay・assets CI・分割大半）はほぼ closed。穴は **体験系の資格情報経路・kick×host 原子化・despawn 整合・outbox タイマー・文書の Spot-Check 期待** へ移った。
