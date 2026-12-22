---
id: s-992
slug: catalog-thumbnails
status: planned
area: [client, world, assets, docs]
surface: [desktop, vr]
depends_on: [s-991]
---

# s-992 — ワールドカタログの遅延サムネイル表示（catalog-thumbnails）

> 対応 Issue: [#992](https://github.com/FRICK-ELDY/alchemy/issues/992)

**届ける結果（体感 1 文）:** Home のワールドカードにサムネイルが遅延表示され、画像の読み込みを待たずに見た目で行き先を選べる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（E. 再訪時の Home）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 許可された参照（接続中 `assets_url` 整合等）のみを可視カードから遅延取得し、画像の寸法・バイト数・キャッシュ量に上限を設ける | 任意の外部 URL への画像取得（fail-closed で拒否） |
| 画像なし・破損・遅延時でもカードの Join 操作を妨げない | サインイン前の起動経路への画像読み込み追加 |
| スクロール・接続変更・ログアウト時に別カードや別会員へ画像キャッシュが残らない | 新規依存パッケージの無断追加 |

## 完了条件

- [ ] 許可済み参照のみを可視カードから遅延取得し、寸法・バイト数・キャッシュ上限を守る実装とテストを追加する
- [ ] 画像なし・破損・遅延でも Join 可能であること、未知外部 URL を拒否すること、スクロール・接続変更・ログアウトで別カード／別会員へ残留しないことをテストで固定する
- [ ] [`client.md`](../../../0_doc/architecture/client.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) を同一 PR で更新する
- [ ] 関連テスト・フォーマット・clippy（および Elixir 変更時は `mix format` / `mix test`）が通る。完了 PR で `status: done`・`Closes #992`

## 主変更境界

- `world-server/`・`assets-server/`（参照契約が必要時）
- `client/app/src/api/assets_fetch.rs`・Home カード描画

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-991](s-991-catalog-preview.md)
