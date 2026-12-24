---
id: s-1116
slug: federated-alch-uri-allowlist-fetch
status: planned
area: [world, assets, app, protocol]
surface: [desktop, vr]
depends_on: [s-1115]
---

# s-1116 — 許可台帳ベース外部 `alch://<authority>/blob/<64-hex>` の安全フェッチと所有権境界

> 対応 Issue: [#1116](https://github.com/FRICK-ELDY/alchemy/issues/1116)  
> 親計画: [federation-and-relay-rollout-plan.md](../../memo/federation-and-relay-rollout-plan.md) · 参照: [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) · [assets-threat-model.md](../../../0_doc/architecture/assets-threat-model.md)

**届ける結果（体感 1 文）:** 運営者が明示承認した外部 Assets authority の `alch://<authority>/blob/<64-hex>`（StaticMesh / Texture2D）を、自拠点の認証トークンを一切漏らさず `blake3` 整合検証付きで安全に取得・表示できる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server` が自拠点承認済みの外部 Assets authority 許可リスト（`s-1115` 連合台帳由来、既定空）を認証済み専用設定エンドポイント経由でクライアントへ配布し（未認証 `GET /api/v1/operator` の厳密 4 フィールド契約は変更しない）、未承認ホスト・私設網／リンクローカル／予約 TLD／IP リテラルは引き続き HTTP 送信ゼロで fail-closed 拒否する | 任意の未承認外部ホストや一般ユーザーが入力した任意 HTTPS URL からのアセット取得、および未認証エンドポイントでの連合先一覧公開 |
| `client/app/src/api/assets_fetch/`（`StaticMesh`・`Texture2D`）が許可済み外部 authority へアクセスする際、自拠点 User Bearer `Authorization` を構造上除外し、リダイレクト禁止（`redirects(0)`）・`blake3` 厳格照合・`AssetDecodeBudget` 適用を強制する | 外部運営による 302 リダイレクト先（外部 R2 presigned URL 等の別ホスト転送）追従、外部運営へのアセットアップロード、外部ユーザーへの Grant 付与、Market License Token 越境検証 |
| `assets-server` 側で外部検証済み `PlaceRead`（承認済み連合 World JWKS を台帳経由で検証、未登録 World は fail-closed 拒否）または明示公開 blob の最小読取境界を定義する | `alch://.../vcs/` の外部リポジトリ解決や、Proprietary 検疫ヒューリスティックの OSS 実装 |

## 完了条件

1. `world-server` に認証済みの外部 Assets authority 許可リスト取得エンドポイント（例: `GET /api/v1/federation/asset-authorities`、正規化済み公開 DNS authority＋許可スキーム、既定 `[]`）を追加し、既存の未認証 `GET /api/v1/operator`（`s-966` 4 フィールド契約）を壊さず、私設網／IP／予約 TLD は登録・配布の両方で fail-closed 拒否する。
2. `client/app/src/api/assets_fetch/` で `alch://<authority>/blob/<64-hex>` を解決する際:
   - 自 `assets_url` と一致する場合は既存どおり自拠点認証経路（現行リダイレクト設定含む）を使う。
   - 承認済み外部 authority と一致する場合は、自拠点 User Bearer `Authorization`・Cookie 等を一切付与しない専用 HTTP クライアントで取得し、`redirects(0)`・サイズ上限・`blake3` ハッシュ一致・`AssetDecodeBudget` を検証する。
   - 許可リストにない authority は HTTP リクエストを 1 回も送出せずに拒否する。
3. `assets-server` に外部読取の所有権境界を実装し、以下を否定系テストで固定する:
   - 未登録外部 World 署名の `PlaceRead` トークンは `401`/`403` で拒否される。
   - 外部 authority 向けリクエストに自拠点 `Authorization` ヘッダが含まれないこと。
   - 許可外 authority の `alch://`・改ざん `blake3`・`302` リダイレクトによる未承認ホスト／私設網への SSRF 誘導・接続切替後の旧許可リスト残存がいずれも遮断される。
4. Elixir `mix test`（`world-server`・`assets-server`）・`mix format`、および Rust `cargo test -p client`・`cargo clippy --all-targets -- -D warnings` が緑である。
5. [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md)・[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)・[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)・[trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) を同期する。

## 主変更境界

- `world-server/lib/world/federation/`・`world-server/lib/world_web/controllers/`・`world-server/lib/world_web/router.ex`（認証済み外部 authority 配布エンドポイント；`operator_controller.ex` の `s-966` 4 フィールド契約は非変更）
- `assets-server/lib/assets/`・`assets-server/lib/assets_web/`（承認済み外部 World JWKS / 公開読取境界）
- `client/app/src/api/assets_fetch/`（外部 authority 許可判定・`Authorization` 除外クライアント・`blake3` 照合）
- `.workspace/0_doc/architecture/current/{05_assets_server.md,06_world_server.md,10_client_app.md}`・`.workspace/0_doc/architecture/trust-boundary.md`

← [親計画](../../memo/federation-and-relay-rollout-plan.md) · [目次](../../README.md)
