# 利用規約バージョンの公開・切替手順（x014a）

実装正本: [x014a](../../roadmap/slices/x014a-auth-tos-version-gate.md) · 境界: [trust-boundary.md](../architecture/trust-boundary.md) · 背景: [Protection_of_Minors_in_Calling_Services.md](../../roadmap/Protection_of_Minors_in_Calling_Services.md)

## 3 つの「版」

| 名前 | どこにあるか | 意味 |
|:---|:---|:---|
| **公開版** | auth `Auth.Tos`（`config :auth, tos_version / tos_url` · env `TOS_VERSION` + `TOS_URL`） | 現在ユーザーに提示・同意させる規約の版と、**その版固定 URL** |
| **同意済み版** | auth `users.tos_version`（JWT クレーム `tos_version`） | そのユーザーが明示同意した版（登録・再同意で更新） |
| **要求版** | world `config :world, required_tos_version`（env `WORLD_REQUIRED_TOS_VERSION`） | Room Token / Allocation 発行の条件。JWT `tos_version` と**完全一致**（文字列等値・大小比較なし） |

world は **fail-closed**: 要求版が未設定・空、JWT に `tos_version` なし、不一致のいずれも `403 tos_reconsent_required`。`WORLD_ALLOW_ANON_TOKENS=true` のときだけ、JWT なし（匿名）はゲートを通る。

## 公開手順（新しい版 B を出す）

**順序は必ず auth → world。** world を先に上げると、auth がまだ B を同意できないため全員が入室不能になる。

**auth → world の間の窓**: auth が B を公開してから world が B を要求するまでの間、**新規登録者**と**この間に再同意したユーザー**は JWT が B になる。world がまだ A を要求している間は、この JWT も 403 tos_reconsent_required になり、client 上は「同意 → 再 Join → 403 → 再提示」を繰り返す（自動リトライはしない）。窓を最小化するため、auth と world は**続けて**デプロイし（手順 2 の直後に 4）、窓の間の新規登録は告知で避ける。world が B になった時点で、この窓で B に同意したユーザーは再同意なしで入室できる。

1. 規約 B の本文を **版固定 URL**（例 `https://…/terms/B`）で公開する。可変 URL（`/terms/latest` 等）は不可。版 A の URL は A の本文のまま残す。
2. **auth**: `TOS_VERSION=B` と `TOS_URL=<B の URL>` を**セットで**設定して再起動する（片方だけ・`https://` 以外・URL に版文字列を含まない・空白のみ・64 byte 超は起動時に拒否）。
3. 確認: `GET /api/v1/auth/tos`（要 Bearer）が `{"tos_version":"B","tos_url":"…"}` を返す。
4. **world**: `WORLD_REQUIRED_TOS_VERSION=B` を設定して再起動する。
5. 確認: 同意済み版が A のアカウントで `POST /api/v1/rooms/:room_id/tokens` → `403 {"error":"tos_reconsent_required"}`。`POST /api/v1/auth/tos`（`tos_version=B`・`tos_agreed=true`）後の JWT では Token が発行される。

env を使わない場合は `auth-server/config/config.exs`（`tos_version` / `tos_url`）と `world-server/config/config.exs`（`required_tos_version`）を**同じ版**にして同順でデプロイする。

## ロールバック（B → A に戻す）

**逆順: world → auth。** world の要求版を先に A へ戻し、次に auth の公開版を A に戻す。auth を先に戻すと、world が B を要求したまま新規は A しか同意できず入室不能になる。一方 world を先に戻すと、**B 同意済みユーザーは A 要求の world に対して即座に 403** になり、auth がまだ B を公開している間は A を提示した POST /tos も 409 になるため、auth を A に戻し終えるまで復帰できない。**どちらの順でも窓がある**ので、続けて実施し、窓の間は告知する。

- 同意履歴は `users.tos_agreed_at` / `tos_version` の最新 1 件のみ。ロールバックしても B 同意済みユーザーの値は A に戻らない（A 要求の world に対しては不一致 → 再同意が必要）。必要なら運用で再同意させる。

## 旧 JWT・既存ユーザーの復帰

| 状態 | 症状 | 復帰 |
|:---|:---|:---|
| x014a デプロイ**前**に発行された access JWT（`tos_version` なし） | auth `/api/*` が `401`（`missing_tos_version`）。world でもクレーム欠落は fail-closed で `403 tos_reconsent_required` となり、client は規約プロンプトを開くが `GET /tos` が 401 で「Could not load the Terms」になる（client は 401 で自動 refresh しない） | **再ログイン**（または access の自動 refresh 後）。refresh / login は同意済み版を JWT に載せる。**x014a の初回ロールアウトも auth → world の順**（world を先に上げない） |
| 同意済み版 ≠ 要求版（A のまま・B 要求） | world で `403 tos_reconsent_required`。auth `/me`・`/tos` は通る | client が規約 URL と版を表示 → **「I agree」**（`POST /api/v1/auth/tos`）→ 新 access JWT → もう一度 Join |
| 提示後に公開版が A→B へ変わった | `POST /tos` が `409`（最新版・URL を返す）。**何も記録しない** | client が B を再提示。**再度の明示操作**後にのみ同意（A への同意を B として記録しない） |
| 既発行 Room Token | 失効しない（TTL 満了・次回更新で遮断） | 保証外（[trust-boundary.md](../architecture/trust-boundary.md)） |

再同意 API は**提示した access JWT との交換**であり、新 JWT の `exp` は提示 JWT を超えず、提示 JWT は失効する（延長・複製不可）。残寿命が尽きた JWT は `401`（再ログイン / refresh）。登録（`POST /register`）は提示版ではなく書込時点の公開版を記録する。再同意 API は refresh token を発行しない。client は既存の refresh token を保持し、その次回ローテーションで更新済み `tos_version` の JWT が出る。

## 通報用の一時保持・提出先の案内（初回通話前）

通話（音声）導線の実装は [x014b](../../roadmap/slices/x014b-world-voice-p2p-gate.md) / [x0152](../../roadmap/slices/x0152-client-personal-space-and-voice-ui.md) / [x0154](../../roadmap/slices/x0154-client-voice-report-ui-and-wan-e2e.md) 系で行う。x014a の範囲では、**規約本文（版固定 URL 上）に次を含めること**を公開手順の必須チェックとする。再同意ゲートにより、この本文に同意するまで入室（＝通話導線）に到達しない。

- 通報用に端末 RAM 上へ**音声を一時保持**する範囲・最大時間（現行設計: 最大 60 秒）と、保持が端末内に留まること
- **ユーザーが明示確定したときだけ**、選択した音声を運営へ送信すること（自動送信しない）
- **提出先**（運営の通報窓口）と、送信後の取扱い・保持期間

これらを変更するときは**新しい版**として公開し、上の手順でユーザーに再同意させる。通話 UI 側での初回通話前の再掲は x0152 / x0154 の責務（x014a では未実装）。

## 保証しない

- 規約全文のインゲーム表示（URL 表示のみ）・規約同意だけでの適法性や保護者同意の保証
- Stage 1 / Stage 2 の切替（規約版と運用で管理）
- 既発行 Room Token の即時失効
- 部屋の作成・公開範囲変更・乗っ取り系エンドポイントは版ゲート対象外（門番は `POST /api/v1/rooms/:room_id/tokens` のみ）。旧版ユーザーが Create を押すと、ホスト起動が `tos_reconsent_required`（host プロセス終了コード 79）で失敗し、空の dormant 部屋が残りうる（client は規約プロンプトを開く）
