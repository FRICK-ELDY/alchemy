---
id: s-989
slug: home-destinations
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-979, s-974]
---

# s-989 — 再訪 Home の行き先整理と空・失敗状態（home-destinations）

> 対応 Issue: [#989](https://github.com/FRICK-ELDY/alchemy/issues/989)

**届ける結果（体感 1 文）:** 認証後の Home で「みんなの世界を探す」「世界をつくる」など利用できる行き先が分かり、公開 0 件や取得失敗時でも次の一手を選べる。

根拠: [alchemy-gateway-plan.md](../../memo/alchemy-gateway-plan.md)（§3）· [alchemy-gateway-slice-plan.md](../../memo/alchemy-gateway-slice-plan.md)（E. 再訪時の Home）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既存カタログ API を使い「探す」「つくる」を整理し、空・読込中・失敗を明確に区別して再試行・庭で試す・許可された作成を提示する | 新規サーバー API の追加（[s-991](s-991-catalog-preview.md) 以降で扱う） |
| 未実装のフレンド枠・架空の人数表示を Home から外す | 「前回の続きを楽しむ」の履歴永続化（[s-990](s-990-home-resume.md)） |
| 所属表示・主催権限（`server_operator`）・ルーム可視性制限を維持し迂回しない | |

## 完了条件

- [ ] 公開 0 件・複数件・取得失敗・主催設定 ON/OFF・認証切れをテストで再現し、それぞれ適切な状態表示と操作（再試行・庭・許可された Join / Host）が選べることを固定する
- [ ] 未実装の「Friends coming soon」枠が出ないこと、既存の所属表示と可視性制限が維持されることを確認する
- [ ] 変更ファイルが 500 行以下ルールを満たし、`cargo fmt`・`clippy --all-targets -D warnings`・関連テストが通る。完了 PR で `status: done`・`Closes #989`

## 主変更境界

- `client/app/src/system_ui/dash/worlds/{main_hub,organizing}.rs`
- `client/app/src/system_ui/dash/home/`

← [スライス計画書](../../memo/alchemy-gateway-slice-plan.md) · 前: [s-979](s-979-responsive-dash.md) / [s-974](s-974-async-restore.md) · 次: [s-990](s-990-home-resume.md) / [s-991](s-991-catalog-preview.md)
