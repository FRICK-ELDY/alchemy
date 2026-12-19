---
id: x014a
slug: auth-tos-version-gate
status: done
---

# x014a — 利用規約バージョン強制と再同意ゲート（`tos_version`）

> **ID:** `x014a` · **slug:** `auth-tos-version-gate` · **status:** `done` · **area:** `[auth, world, client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x0145]`

体感 1 文: 通話・未成年保護条項を含む最新利用規約に未同意のアカウントは入室前に再同意を求められる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 2.2 · §5.3 · [x0145](x0145-auth-age-tier-jwt.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| `auth-server` 発行 JWT にユーザーの同意済み `tos_version` クレームを含め、検証スキーマで検査する | Stage 1 / Stage 2（課金・電気通信事業届出）の環境変数コード切替（§5.3: 運用と ToS 版で管理） |
| 認証済みユーザーが、クライアントに提示された版 `tos_version` と明示同意を送って新セッション JWT を得る API（`POST /api/v1/auth/tos`）を提供する。最新の公開版と一致しない場合は `409` と最新版の版番号・版固定 URL を返し、同意履歴を更新しない | 生年月日・`age_tier` の変更手段、規約同意だけでの適法性・保護者同意の保証 |
| `world-server` が設定された `required_tos_version` と JWT `tos_version` を照合し、不一致・欠落時は Room Token / Allocation 発行を `403 tos_reconsent_required` で fail-closed 拒否する | 既発行 Room Token の即時失効（TTL 満了または次回更新で遮断） |
| `client` が `tos_reconsent_required` を受けた際、規約 URL 表示と明示同意操作から再同意 API を呼んで復帰できる最小 UI を持つ | 規約全文のインゲーム HTML レンダリング；XR 単独での再同意 UI（Desktop 側で行う）；登録時の版束縛（登録は書込時点の公開版を記録し、版束縛は再同意 API のみ） |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | auth JWT `tos_version` + 再同意 API + world 入室ゲート + client 最小再同意 UI + テスト | **done** |

## 完了条件

1. 登録・ログイン・refresh で発行される access JWT に `tos_version` が載り、再同意 API で現在サーバー設定の `tos_version` へ更新・再発行できる。
2. `world-server` の `required_tos_version` と一致しない JWT で `POST /api/v1/rooms/:room_id/tokens` を呼ぶと `403 tos_reconsent_required` になる。
3. `client` が `tos_reconsent_required` 応答時にクラッシュや無限リトライを起こさず、ユーザーの明示同意操作で再取得・再入室できる。
4. [trust-boundary.md](../../0_doc/architecture/trust-boundary.md) の auth / world HTTP 門番に `tos_version` ゲートと非保証（TTL 内既発行 Room Token）を追記する。
5. 版 A の表示後に最新版が B に変わった場合、A への同意を B として記録・発行しない。B を再提示し、再度の明示操作後にのみ復帰する。公開手順に auth の公開版・world の要求版の切替順と旧 JWT の復帰手順を記す。通報用の一時保持・提出先は、規約本文（版固定 URL）への記載を公開チェックとして必須にし（再同意ゲートにより同意前は入室不可）、通話 UI での初回通話前の再掲は x0152 / x0154 で行う。

## 後続

- 音声経路門番（[x014b](x014b-world-voice-p2p-gate.md)）・監査ログ（[x014c](x014c-world-connection-audit-log.md)）と併せて入室コンプライアンス要件を完結させる

← [目次](../README.md) · [x0145](x0145-auth-age-tier-jwt.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
