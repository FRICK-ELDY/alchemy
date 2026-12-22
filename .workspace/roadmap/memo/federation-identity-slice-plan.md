# Alchemy メモ — 運営者 ID と所属表示（P0〜P1）スライス実施計画書

* **種別**: `memo/` 実装分割（正本は各 [`../slices/onboarding/s-*`](../slices/onboarding/)）
* **日付**: 2026-12-22
* **設計元**: [`federation-identity-plan.md`](federation-identity-plan.md)
* **関連**: [`federation-plan.md`](federation-plan.md) · [`federation-lab-plan.md`](federation-lab-plan.md)

---

## 1. 目的

[federation-identity-plan.md](federation-identity-plan.md) の P0〜P1（「どこの、だれ」を画面と端末境界・接続前照合まで完成させる段階）を、**1 PR = 1 縦スライス**の 4 スライスに分割して実装する。

- **最初のゴール（P0）**: 同じ PC で二人の `alice`（`@alice@a.example` / `@alice@b.example`）を切り替えたとき、利用者にもプログラムにも別人だと分かること。
- **到達点（P1）**: 同一 Client の A→B→A 切替・再起動・運営差し替えで資格や履歴が混線せず、保存済み資格を送る前に接続先運営を照合できること（他運営の会員受入れは P2 以降）。

---

## 2. 依存関係とスライス一覧（1 PR = 1 スライス）

```mermaid
flowchart TB
  S1["s-963 #963 (P0)<br/>Slice 1: auth-server 運営者設定<br/>+ GET /api/v1/auth/me 拡張"]
  S2["s-964 #964 (P0)<br/>Slice 2: Client 所属モデル・識別固定試験<br/>+ Home 所属表示"]
  S3["s-965 #965 (P1)<br/>Slice 3: Client 端末状態の運営者境界分離<br/>+ 運営 ID 不一致検知"]
  S4["s-966 #966 (P1)<br/>Slice 4: 接続前運営確認 GET /api/v1/operator<br/>+ 資格送信前ゲート"]

  S1 --> S2
  S2 --> S3
  S3 --> S4
  S1 -.->|Auth 側の運営設定を共有| S4

```

| 順 | 優先 | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|:---|
| 1 | P0 | [s-963](../slices/onboarding/s-963-operator-identity-auth-me.md) | [#963](https://github.com/FRICK-ELDY/alchemy/issues/963) | `auth-server` に運営者設定と検証を導入し、`GET /api/v1/auth/me` に `operator` を追加 | `auth-server/` · `architecture/auth-server.md` · `architecture/current/04_auth_server.md` · `architecture/trust-boundary.md` | — |
| 2 | P0 | [s-964](../slices/onboarding/s-964-client-affiliation-display.md) | [#964](https://github.com/FRICK-ELDY/alchemy/issues/964) | 会員内部 ID `(operator_id, user_id)`・固定試料テスト・`/me` 世代ガード取得・Home 所属表示（狭幅・XR 同期含む） | `client/app/src/{api/auth,surface/desktop/session_flow,system_ui/dash}/` · `architecture/client.md` · `architecture/current/10_client_app.md` | s-963 |
| 3 | P1 | [s-965](../slices/onboarding/s-965-client-operator-state-isolation.md) | [#965](https://github.com/FRICK-ELDY/alchemy/issues/965) | `OnboardingPrefs` / `ConnectionProfile` / `RefreshVault` の `operator_id` 拘束・不一致時の自動再送停止・A→B→A 混線ゼロ | `client/app/src/{prefs/operator,api/refresh_vault.rs,surface/desktop}/` · `architecture/client.md` · `architecture/current/10_client_app.md` · `architecture/trust-boundary.md` | s-964 |
| 4 | P1 | [s-966](../slices/onboarding/s-966-pre-connect-operator-verification.md) | [#966](https://github.com/FRICK-ELDY/alchemy/issues/966) | Auth / World / Assets の公開 `GET /api/v1/operator` と Client の資格送信前照合ゲート（不一致と障害を区別） | `{auth,world,assets}-server/` · `client/app/src/api/operator.rs` · `architecture/` | s-963, s-965 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライス文書の `status` のみ更新する。

---

## 3. 本計画全体の非保証（P2 以降へ先送り）

- 外部ログイン・外部 JWT 受入れ・OIDC・WebFinger・公網ドメイン公開
- 案内の連合・訪問の予行・限定訪問（[`federation-plan.md`](federation-plan.md)）
- サーバー永続データ側の operator_id 起動時照合（federation-identity-plan §2.1）。本計画群では未割当で、後続課題とする
- 部屋内の他参加者への所属表示および `protocol/` ワイヤ形式の変更
- 既存 `jwt_issuer`（`alchemy-auth` / `alchemy-world`）のドメイン書き換え、既存 `owner_sub` 等の拠点内データ一括移行
- 2 拠点ローカルラボの Docker Compose / PowerShell スクリプト整備（[`federation-lab-plan.md`](federation-lab-plan.md) 側で別途扱う）
- 新規依存パッケージの追加、および既存の認証・署名・権限検証の緩和

---

← [`README.md`](../README.md) · [`federation-identity-plan.md`](federation-identity-plan.md)
