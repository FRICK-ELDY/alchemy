---
id: x0145
slug: auth-age-tier-jwt
status: done
---

# x0145 — auth Age Gate と JWT `age_tier`

> **ID:** `x0145` · **slug:** `auth-age-tier-jwt` · **status:** `done` · **area:** `[auth, docs]` · **depends_on:** `[x0144]`

体感 1 文: 13歳未満は登録できず、ログイン後の JWT に `age_tier` が入る。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) · §5.2 候補1 · §5.4 · [x0144](x0144-zoning-wire-enums.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| 申告 `birthday` から `age_tier`（`minor` / `adult`）を一貫算出する | 申告の真実性・なりすまし防止・保護者同意・公的年齢証明 |
| 登録時に13歳未満を拒否する（COPPA ゲートの**存在**） | 実年齢の証明 |
| 発行 JWT に `age_tier` クレームを載せる（生年月日は載せない） | JWT への `p2p_allowed` 追加（§5.2: 載せない） |
| 検証時に `age_tier` 欠落トークンを拒否する | ゲート導入前の13歳未満 DB 行のログイン／JWT発行停止（当該行も `"minor"` として発行しうる） |
| | 発行済み JWT の `age_tier` 鮮度（TTL 内は発行時固定）・通話条項付き ToS / Stage コードゲート |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | Age Gate 検証 + JWT クレーム + テスト | **done** |

## 完了条件

1. 13歳未満の登録が拒否される。
2. 13〜17歳は `age_tier=minor`、18歳以上は `adult` として JWT に載る。
3. JWT に `birthday` / `p2p_allowed` が無い。
4. 保証表（auth）に「申告ベースの `age_tier`」が明記される。

## 後続

- [x0146](x0146-world-content-rating-gate.md) world が JWT `age_tier` を読む
- [x0148](x0148-client-minor-zoning-ui.md) client UI が `age_tier` を読む
- [x014a](x014a-auth-tos-version-gate.md) 利用規約バージョン強制と再同意ゲート

← [目次](../README.md) · [x0144](x0144-zoning-wire-enums.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
