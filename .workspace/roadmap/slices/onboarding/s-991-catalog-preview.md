---
id: s-991
slug: catalog-preview
status: planned
area: [client, world, docs]
surface: [desktop, vr]
depends_on: [s-989]
---

# s-991 — ワールドカタログの表示名・短い説明プレビュー（catalog-preview）

> 対応 Issue: [#991](https://github.com/FRICK-ELDY/alchemy/issues/991)

**届ける結果（体感 1 文）:** Home の公開セッション一覧で Room ID だけでなくワールドの表示名や短い説明を見て行き先を選べる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（E. 再訪時の Home）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server` のカタログ応答と Client の `RoomSummary` に任意の表示名・短い説明を追加し、既存の可視性・年齢レーティング判定後の一覧のみに返す | サムネイル画像の取得・描画（[s-992](s-992-catalog-thumbnails.md)） |
| 項目を返さない旧サーバーに対しても既存の Room ID 表示へ安全にフォールバックする | 非公開・年齢制限対象のプレビュー露出 |
| 欠損・長文・制御文字を含む値でもレイアウトを崩さない | オンライン人数・フレンド一覧の公開 API |

## 完了条件

- [ ] `world-server` のカタログ応答へ任意の表示名・短い説明を追加し、既存の可視性・年齢判定を厳守する
- [ ] Client の `api/world.rs` と Home 一覧で新旧 Client / Server 互換・欠損・長文・非公開・年齢制限をテストで固定する
- [ ] [`world-server.md`](../../../0_doc/architecture/world-server.md)・[`06_world_server.md`](../../../0_doc/architecture/current/06_world_server.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) を同一 PR で更新する
- [ ] Elixir（`mix format`・`mix test`）と Rust（500 行以下・`cargo fmt`・`clippy --all-targets -D warnings`・関連テスト）が通る。完了 PR で `status: done`・`Closes #991`

## 主変更境界

- `world-server/lib/world_web/`（カタログ応答・テスト）
- `client/app/src/api/world.rs`・Home UI

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-989](s-989-home-destinations.md) · 次: [s-992](s-992-catalog-thumbnails.md)
