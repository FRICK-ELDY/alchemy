# x015b — Web Guest：二重タブ境界（locks + HB UX）

> **ID:** `x015b` · **slug:** `web-guest-session-bounds` · **status:** `planned` · **area:** `[client, docs]` · **surface:** `[web]` · **depends_on:** `[x015a]`  
> **旧 ID:** `x0161`（2026-12-13 renumber）

体感 1 文: タブを増やしても、盗まれたセッションで自分を蹴り出し続けられない。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D8

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `navigator.locks` で同一 `roomId` の二重アクティブタブをクライアント側で抑止し、分かる UI を出す | サーバ T1 ロジックの再実装（[x0156](x0156-wt-gateway-auth-skeleton.md) 済み前提） |
| Gateway の 3 本目拒否（`session_conflict`）をユーザー向けメッセージに落とす | 最古セッション置換 |
| ハートビート欠落で死んだ接続が掃除されることを結合または手順で確認 | Intent 後勝ちの変更（host 既存のまま） |

## 完了条件

1. 2 タブ目が lock 待ちまたは明示メッセージになる手動／自動テスト。
2. サーバが 3 本目を拒否したとき、正規 2 本が維持される（x0156 の回帰を含む）。
3. 「最古を切って入れ替え」経路がコードに残っていない。

← [分割計画](../memo/web-guest-slice-plan.md) · [x015a](x015a-web-guest-minimal-join.md)
