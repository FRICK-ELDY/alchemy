---
id: x015b
slug: web-guest-session-bounds
status: done
---

# x015b — Web Guest：二重タブ境界（locks + HB UX）

> **ID:** `x015b` · **slug:** `web-guest-session-bounds` · **status:** `done` · **area:** `[client, relay, docs]` · **surface:** `[web]` · **depends_on:** `[x015a]` · **issue:** [#662](https://github.com/FRICK-ELDY/alchemy/issues/662)  
> **旧 ID:** `x0161`（2026-12-13 renumber）

体感 1 文: タブを増やしても、盗まれたセッションで自分を蹴り出し続けられない。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D8

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 同一 `roomId` の二重アクティブ抑止契約（lock 名 `alchemy-room-{roomId}`・`IfAvailable`/`Wait`・**steal なし**）と分かるユーザー文言を、注入可能な API + 自動テストで固定する | ライブ `navigator.locks` 結線・ブラウザ DOM UI・入室オーケストレーションへの自動配線（x015a と同様の注入境界） |
| Gateway の 3 本目拒否（`session_conflict`）をユーザー向けメッセージに落とす | サーバ T1 ロジックの再実装（[x0156](x0156-wt-gateway-auth-skeleton.md) 済み前提）；最古セッション置換 |
| ハートビート欠落で死んだ接続が掃除されることを結合または手順で確認 | Intent 後勝ちの変更（host 既存のまま） |

## 完了条件

1. 2 タブ目が lock 待ちまたは明示メッセージになる手動／自動テスト。
2. サーバが 3 本目を拒否したとき、正規 2 本が維持される（x0156 の回帰を含む）。
3. 「最古を切って入れ替え」経路がコードに残っていない。

## 実装メモ

| 境界 | 内容 |
|:---|:---|
| `client/web-guest` | `session_bounds`: lock 名 `alchemy-room-{roomId}`、`IfAvailable` / `Wait`（**steal なし**）、`session_conflict` → ユーザー文言。`InMemoryRoomLocks` で自動テスト |
| `wt-gateway` | `AuthEvent::HeartbeatMiss` → `disconnect` と同型で当該 conn の T1 スロットのみ解放（application close code は出さない；`AuthTimeout` 流用禁止）。`SessionTable::try_register` は容量超過時に **evict しない** |

ライブ `navigator.locks` / WT ランタイム結線は非保証（x015a 方針 A と同様の注入境界）。

## 再現手順

```powershell
cd client
cargo test -p alchemy-web-guest
cargo build -p alchemy-web-guest --target wasm32-unknown-unknown --release

cd ../wt-gateway
cargo test --features vector-harness third_session_conflict_keeps_existing_two
cargo test --features vector-harness heartbeat_miss_frees_t1_slot_without_replacing_survivor
```

### HB 掃除（ランタイム手順）

1. 同一 `(sub, room_id)` で認証済み WT を 2 本まで張る。
2. 片方の制御 Stream ハートビートを止め、Gateway ランタイムが欠落を検知したら `AuthEvent::HeartbeatMiss`（または同等の `disconnect`）を投げる。
3. 落ちた側の T1 スロットが空き、3 本目が新たに認証できる。生存中のもう 1 本は維持される（最古置換なし）。

← [分割計画](../memo/web-guest-slice-plan.md) · [x015a](x015a-web-guest-minimal-join.md)
