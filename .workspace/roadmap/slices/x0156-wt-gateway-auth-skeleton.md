---
id: x0156
slug: wt-gateway-auth-skeleton
status: done
---

# x0156 — WT Gateway：1-RTT 認証骨格（Zenoh なし）

> **ID:** `x0156` · **slug:** `wt-gateway-auth-skeleton` · **status:** `done` · **area:** `[relay, docs]` · **depends_on:** `[x0155]` · **issue:** [#652](https://github.com/FRICK-ELDY/alchemy/issues/652)

体感 1 文: 不正な券や部屋またぎの接続は、バスに触る前に切られる。

根拠: [web-guest-transport-auth-design.md](../memo/web-guest-transport-auth-design.md) D4b / D6–D8 / **D19** · [web-guest-slice-plan.md](../memo/web-guest-slice-plan.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| WebTransport 受理後、**制御 Stream で ticket を受け取る 1-RTT を既定**とする。認証完了まで allocate / zenohd を開かない | `headers` 最適化の必須実装（任意。`protocols` で交渉可） |
| world JWKS で ticket 検証。`aud`・`role=guest`・`room_id`+`wire_cap` → `allowed_prefix` 固定。**検証入力は x0155 の protocol ベクタを参照**（独自コピー禁止） | 実 Zenoh put/sub（[x0158](x0158-wt-gateway-zenoh-echo.md)） |
| 有界 T1 **fail-closed**: 同一 `(sub, room_id)` ≤ 2。3 本目は拒否（close code） | クライアント `navigator.locks`（[x015b](x015b-web-guest-session-bounds.md)） |
| Origin 許可リスト外・締切超過・サイズ超過は切断。認証失敗理由のメトリクス | 本番規模の負荷試験 |
| Cookie による WT 認証を実装しない | allocate 署名（[x0157](x0157-relay-wt-ticket-allocate.md) が拠点 CA） |

## 完了条件

1. 偽 `aud` / 期限切れ / 欠落 claim の ticket で allocate が一度も走らないテスト（**protocol ベクタ使用**）。
2. 同一 sub+room で 3 本目が拒否され、既存 2 本が生き残る。
3. 認証前に送った Datagram / 他 Stream が処理されない。
4. prefix 計算が P2（`room_id`+`wire_cap`）である単体テスト。
5. 新規クレート依存は人承認済み（または既存のみ）。
6. 制御 Stream の ticket フレーム解釈が設計メモ §5／protocol 定義と一致（独自方言なし）。

## 実装メモ

- クレート: [`wt-gateway/`](../../../wt-gateway/)（Apache-2.0）
- 制御契約: [`protocol/src/wt_control.rs`](../../../protocol/src/wt_control.rs)（frame / close code / `protocols` / P2 prefix）
- 共有ベクタ: [`protocol/testdata/wt_ticket/`](../../../protocol/testdata/wt_ticket/)（`load_shared_vectors`）

## 後続

- [x0158](x0158-wt-gateway-zenoh-echo.md)

← [分割計画](../memo/web-guest-slice-plan.md) · [x0155](x0155-world-wt-ticket-issue.md)
