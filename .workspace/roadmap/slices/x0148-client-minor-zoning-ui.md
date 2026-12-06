# x0148 — client 未成年ゾーニング UI

> **ID:** `x0148` · **slug:** `client-minor-zoning-ui` · **status:** `planned` · **area:** `[client, system_ui, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x0145, x0146]`

体感 1 文: minor には成人ゾーンが UI に出ない。成人は作成時にレーティングを選べる（最小）。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · [x0145](x0145-auth-age-tier-jwt.md) · [x0146](x0146-world-content-rating-gate.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| JWT の `age_tier` を UI が読む（既存 `jwt_sub` と同様の非検証クレーム読取で可） | サーバー門番の代替（SSoT は world AccessGate） |
| minor 向けに `adult_social` / `nsfw` をカタログ／作成 UI から出さない | DSP リミッター・パーソナルスペース・0秒ミュート |
| adult 向けに部屋作成（または更新）で `content_rating` を最小選択できる | P2P ロック UI・通報 UI・60秒リングバッファ |
| 申告ベース区分である旨をクライアント保証表に書く | 実年齢証明 UI |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | JWT 読取 + カタログ／作成 UI + テスト | planned |

## 完了条件

1. minor セッションで成人レーティング部屋が UI 一覧に出ない（サーバー除外と二重でも可）。
2. adult は作成時にレーティングを選べ、world に送られる。
3. UI を迂回しても world が拒否する（x0146）前提を文書／テストで明示する。

## 後続

- 音声セーフティ・通報 UI は親文書の後続未発行帯

← [目次](../README.md) · [x0145](x0145-auth-age-tier-jwt.md) · [x0146](x0146-world-content-rating-gate.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
