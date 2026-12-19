---
id: x014d
slug: relay-audio-acl-and-presence-spk
status: done
---

# x014d — `zenohd` 音声トピック ACL と `PresenceAssignment.session_pub` 配信

> **ID:** `x014d` · **slug:** `relay-audio-acl-and-presence-spk` · **status:** `done` · **area:** `[relay, host, client, zenoh, docs]` · **depends_on:** `[x0149]`

体感 1 文: `zenohd` が音声パケットを保存せずピア間中継し、受信側は Presence 経由で発言者のセッション公開鍵を確認できる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 4 · §5.1 候補1 · [x0149](x0149-audio-wire-contract.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `relay-server/config.wan.json5` と `config.wan.e2e.json5` で `alchemy/dev/room/*/*/audio/*` に対する `host`・`guest` 双方の `put`（ingress/egress）および `declare_subscriber`（ingress/egress）を明示許可する | `zenohd` での JWT 検証・部屋別動的 ACL・帯域レート制限 |
| `zenohd` に音声用 Storage プラグインやディスク書き出しを一切設定せず、純粋なオンメモリ通過のみを維持する | `wire_cap` トピック名の秘匿（機密性は Room 鍵 AEAD） |
| 既存の sim キー族（`manifest` / `frame` / `presence` / `snapshot` / `sim_state`）に対する `guest` の `put` ingress 拒否を崩さない | `host-server` による音声パケットの購読・ミキシング・再配信 |
| `host-server` が検証済み Room Token の `cnf.spk`（32B Ed25519 公開鍵）を `PresenceAssignment.session_pub` に載せて `host_sig` 署名配信し、`client` がピア別の `(sub -> entity_id, session_pub)` マップを保持する | 実音声ストリームの送受信スレッド（[x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md)） |
| — | **この構成は信頼できるホストでのクローズドα向け**。host 署名付き Presence は world による送信者の認証ではない。また host ロールに同じ Room 鍵が配られ、ACL で購読可能なため、正規 host-server が音声を処理しないことと、改造 host が復号できないことは別。通報側の検証（[x0153](x0153-world-voice-report-api.md)）は別経路。公開音声の信頼境界は [親文書 §6.4](../Protection_of_Minors_in_Calling_Services.md#64-公開音声の判定条件) を参照 |
| — | **音声の低遅延性**: 現行 WAN 経路は `tls/`（TCP）のみで、パケットロス時にヘッドオブラインブロッキングが発生し、`CongestionControl::Drop` はキュー投入前の破棄しか行わない。QUIC / best-effort 経路の採否は後続のトランスポート検証で決める（[親文書 §6](../Protection_of_Minors_in_Calling_Services.md)） |
| — | 距離・可聴範囲による配信カリング（全参加者が `audio_wildcard_key` を購読し、部屋内の全話者フレームを受信する） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | `zenohd` WAN ACL 更新 + `host-server` / `client` Presence `session_pub` 配線 + ACL テスト（`trust-probe` WAN の audio 中継・`check-wan-acl-e2e-coverage.sh`） | **done** |

## 完了条件

1. `config.wan.json5` と `config.wan.e2e.json5` の ACL ルールが一致し、`room/**` や `audio/**` への過剰ワイルドカードを使わず `alchemy/dev/room/*/*/audio/*` のみを許可している。
2. WAN ACL テストで `CN=alchemy-guest` 同士および `CN=alchemy-host` との間で `…/audio/{sub}` の Pub/Sub が疎通し、`guest` から `…/frame` 等への `put` ingress は引き続き拒否される。
3. `host-server` が Presence スロット割当・更新時に検証済み `session_pub`（32B）を `PresenceState` に出力し、`client` が `SharedState` 上で参照できる。
4. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) と [relay-server.md](../../0_doc/architecture/relay-server.md) に `…/audio/*` キー族の脅威×防御×非保証を追加する。キー式セグメントは CN 単位 ACL のため偽装可能であること、ライブ送信者帰属が host 信頼であること、TCP 上の遅延スパイクを非保証に明記する。
5. CN 単位 ACL は入室資格・退室・キックを判定せず、ルーム間のトラフィック分離や帯域隔離を保証しないと記す。クライアント側の受信予算（[x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md)）と Relay / 空間同期への影響計測（[x0154](x0154-client-voice-report-ui-and-wan-e2e.md)）を別に扱う。

## 後続

- [x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md) Zenoh 音声送受信バスと署名検証・Fast Discard

← [目次](../README.md) · [x0149](x0149-audio-wire-contract.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
