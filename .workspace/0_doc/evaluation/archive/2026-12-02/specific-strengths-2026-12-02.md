# Alchemy — プラス点統合一覧（まとめ / 2026-12-02）

> 根拠: [Opus](opus/opus-specific-strengths-2026-12-02.md) · [GPT](gpt/gpt-specific-strengths-2026-12-02.md)  
> 採用: 双方が検証した境界の合意コア＋今回閉じた契約。Opus の継続項目の細かい再加点は主指標にしない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている |
| +2 | 良い設計判断・ベストプラクティス |
| +3 | 同規模平均を明確に上回る |
| +4 | プロダクション級 OSS と遜色ない |
| +5 | 個人プロジェクトでは稀な卓越 |

| 採用合計（概算） | **~+160** |

---

## 今回閉じた契約（格上げ帯）

### auth / world — social revoke・kick

- **Transactional Outbox による social revoke（同一 TX・2hop owner・lease/backoff・event_id 冪等）** `+4`（双方）
  > 前回 -3 の中核を閉じた。Dispatcher タイマー増殖は別弱点。
  > 対象ファイル: `auth-server/lib/auth/social.ex`, `auth-server/lib/auth/world_notify/`

- **kick = denied_subs + epoch rotate の 1 CAS、Token/takeover/handover で拒否** `+3`（双方）
  > public 再入室拒否まで成立。active host lease 残留は別弱点。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`

### assets — 流量

- **重い書き込みの IP×sub RL + PushGate（body 読前 429）** `+3`（双方）
  > 前回コア3サービス唯一の RL 欠落を閉じた。
  > 対象ファイル: `assets-server/lib/assets_web/plugs/rate_limit.ex`, `assets-server/lib/assets/vcs/push_gate.ex`

### shared-sim / host — 既定物理・配信

- **LBVH O(n) rebuild + substep refit、Epoch 経路の clone/確保削減** `+4`（双方）
  > 既定経路の計算量・grow を閉じた（全 heap zero-alloc とは読まない）。
  > 対象ファイル: `client/shared-sim/src/spatial.rs`, `client/host-server/src/sim/epoch.rs`

- **cell ≤1Hz keyframe + client AOI prune** `+2`（双方）
  > 対象ファイル: `client/host-server/src/network_worker/publish/cell.rs`, `client/app/src/bus/frame.rs`

### world — 門番衛生

- **scene/save RL・overlay revision canonical 時リセット・assets CI hermetic** `+2`（双方）
  > P2 帯の大半を閉じた。
  > 対象ファイル: `world-server/lib/world_web/plugs/rate_limit.ex`, `world-server/lib/world/rooms/scene.ex`, `.scripts/ci.sh`

### wire / 文書

- **Moore cell / sim_state / SpawnTicket の runtime E2E・trust-boundary 4 行** `+2`（双方）
  > lod/edit・ACL CI 配線は残件。
  > 対象ファイル: `client/e2e-probe/`, `client/trust/`, `.workspace/0_doc/architecture/trust-boundary.md`

---

## 継続の強い部品（合意コア）

- **auth 認証 SSoT（RS256/kid/JWKS・refresh family・多軸 RL）** `+5` 帯
- **assets CAS / Quota / Grant / Spatial VCS accept path** `+5` 帯
- **world 門番（Room Token・PoP・HostDelegation・SceneBudget・overlay CAS）** `+5` 帯
- **protocol PIN・署名ワイヤ・用途別 topic** `+4` 帯
- **Scene Store × Sim Arena 骨格・LiveEditLedger ファサード** `+4` 帯（移行並走は弱点側）
- **ui-core / ui-text 切り出しと feel_edit 本線** `+3` 帯
- **relay は transport/ACL に限定** `+2` 帯
- **評価駆動の自己改善（スライス完了条件・否定系）** `+4` 帯
- **host Spot-Check 断念と B 案の方針明示（メモ）** `+2`（Opus；文書正本の追随不足は弱点）

---

## スコア感

| 帯 | 概算 |
|:---|---:|
| 今回閉鎖（revoke/kick/RL/物理/cell/P2） | ≈ +20 |
| 継続コア（auth/assets/world/protocol/sim） | ≈ +120 |
| UI / 自己改善 / 方針メモ | ≈ +20 |
| **採用プラス概算** | **≈ +160** |

Opus +504 は継続再掲を含む上限感、GPT +96 は検証できた境界の下限感。まとめは合意コア＋閉鎖分を主指標とする。
