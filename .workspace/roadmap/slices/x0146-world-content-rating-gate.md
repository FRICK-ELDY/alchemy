# x0146 — world 3段階レーティング門番（カタログ＋入室）

> **ID:** `x0146` · **slug:** `world-content-rating-gate` · **status:** `planned` · **area:** `[world, docs]` · **depends_on:** `[x0144, x0145]`

体感 1 文: minor は成人交流・NSFW 部屋が一覧に出ず、直叩き入室も 403 になる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · [x0144](x0144-zoning-wire-enums.md) · [x0145](x0145-auth-age-tier-jwt.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Room に `content_rating`（`all_ages` / `adult_social` / `nsfw`、既定 `all_ages`） | 連合リモートカタログ／`FederationPolicy` |
| JWT `age_tier == minor` のカタログから `adult_social` / `nsfw` をサーバー側で除外 | `allow_p2p` / ダイレクト P2P |
| Room Token / Allocation で minor × 成人レーティングを **403** 遮断（Hard AccessGate） | 接続メタデータ監査ログ（90日） |
| 申告ベース `age_tier` に基づく一貫適用（実年齢証明は非保証） | クライアント UI フィルタ（x0148）・昇格時退室（x0147） |
| | JWT `"minor"` を厳密な「13–17のみ」と解釈すること（x0145: 旧 under-13 行も `"minor"` になりうる） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | schema / migration / catalog filter / AccessGate + テスト | planned |

## 完了条件

1. 既存 Room は既定 `all_ages` で動く。
2. minor JWT のカタログに `adult_social` / `nsfw` が出ない。
3. minor が成人レーティング部屋へ Token / Allocation を要求すると 403。
4. adult は全レーティングへ入室可能（作成・更新経路は最小で足りる）。
5. trust-boundary / world 保証表に申告ベースと門番を追記する。

## 後続

- [x0147](x0147-world-rating-promote-evict.md) 途中昇格時の minor 退室
- [x0148](x0148-client-minor-zoning-ui.md) client UI

← [目次](../README.md) · [x0145](x0145-auth-age-tier-jwt.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
