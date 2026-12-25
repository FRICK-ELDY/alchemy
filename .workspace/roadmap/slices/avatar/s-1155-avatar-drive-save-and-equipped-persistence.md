---
id: s-1155
slug: avatar-drive-save-and-equipped-persistence
status: planned
area: [assets, app, docs]
surface: [desktop, vr]
depends_on: [s-1148, s-1154, s-1101, s-1104]
---

# s-1155 — アバターの Drive 保存・再召喚および `assets-server` アカウント紐づけ着用中アバター永続復元

> 対応 Issue: [#1155](https://github.com/FRICK-ELDY/alchemy/issues/1155)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [05_assets_server.md](../../../0_doc/architecture/current/05_assets_server.md) · [s-1101](../onboarding/s-1101-assets-pre-connect-operator-verification.md)

**届ける結果（体感 1 文）:** 召喚・着用したアバターを Drive へ保存していつでも取り出し着用でき、着用中アバターが `assets-server` にアカウント紐づけで永続化されるため、クライアント再起動時やワールド移動時・別端末ログイン時にも同じアバターのまま遊べる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既存の `assets-server` Drive（`put_back` / `take_out`・Context Radial Save / Inventory UI）で `AvatarRoot` アバター一式（メッシュ・テクスチャ・マテリアル・リグメタ）を完全往復保存・いつでも取り出し召喚＆着用できるようにする（取り出し召喚時は自動的に `AVATAR_OWNER_SUB = local_sub` 付与） | 複数運営（フェデレーション）を跨いだ外部アバター着用権の自動越境・`market-server` 課金 License Token 検証（BSL 境界） |
| `assets-server` にアカウント単位の着用中アバター永続ドメイン（`Assets.Profile.EquippedAvatar` + DB マイグレーション）と HTTP API（`GET / PUT / DELETE /api/v1/profile/equipped_avatar`、`:user_auth` + IP×`sub` レート制限）を新設する。`PUT` / `GET` の双方で **対象 `drive_node_id` が当該 `sub` 本人の所有であり、参照する全 `blake3` の `BlobGrant` が有効であること** を fail-closed 検証する | 未認証ユーザー・匿名セッションに対するサーバー側永続アバター保存 |
| `client/app` は ① アバター着用確定時（[s-1154](s-1154-avatar-trigger-radial-wear-and-acl.md)）に、Drive 未保存アバターであれば必要に応じて Drive へ自動登録または明示保存のうえ `PUT /api/v1/profile/equipped_avatar` をバックグラウンド更新 ② 起動・ログイン復元・ワールド移動（Leave → 別ルーム Join）・再入室時に `GET /api/v1/profile/equipped_avatar` を取得して自動的に自 `user_root` へ復元着用する | 着用中アバターの複数プリセット・フォルダ自動同期（まずは Drive 保存＋現行着用中 1 件の正本永続化に絞る） |
| `AssetsOperatorGate`（`s-1101`）・運営＆会員境界 `(operator_id, account_sub)` キャッシュ隔離（`s-965`）・世代フェンスを徹底し、ログアウト・会員切替・接続先切替時に旧会員のアバターキャッシュや遅着復元応答を即座に破棄する。対象アバターが削除済み・Grant 失効・破損・ネットワーク障害時はクラッシュせずデフォルトアバターへ fail-closed フォールバックする | クライアント端末ローカル設定のみを正本とすること（ローカルはキャッシュ扱い、`assets-server` が SSoT） |

---

## 設計境界・契約

- **`assets-server` HTTP API 契約（`MPL-2.0`）**:
  - `GET /api/v1/profile/equipped_avatar`: 認証済み `sub` の現在の着用中アバター参照（`drive_node_id`, `updated_at`, 必要な解決済み `blake3` リスト＋短命 `spawn_ticket`［任意 `room_id` 指定時］）を返す。未設定は `200 {"equipped_avatar": null}`。保存済みノードが削除または Grant 失効していた場合は fail-closed で `null` 扱い（または明示状態コード）として未所有アバターを返さない。
  - `PUT /api/v1/profile/equipped_avatar`: `{ "drive_node_id": "..." }` を受け取り、当該 `sub` が所有者かつ有効なアバター Prefab／全参照 `blake3` の Grant 所持者であることを検証して原子的 Upsert。非所有・不存在・Grant 欠落は `403` / `404` / `422` で fail-closed 拒否。
  - `DELETE /api/v1/profile/equipped_avatar`: 着用解除（デフォルトアバターへ戻す・冪等 `204`）。
- **ワールド移動・再起動フロー**:
  1. ルーム Join 完了（`Presence` 帰属 `user_root` 確立）直後に、`AssetsOperatorGate` が `Verified` であれば `GET /api/v1/profile/equipped_avatar?room_id=<room_id>` を非同期取得（3xx リダイレクト禁止・タイムアウト付き）。
  2. 取得した `drive_node_id` / `spawn_ticket` を用いて、自 `user_root` へ `AvatarWearer` 着用提案を発行し、ワールド移動後もシームレスに同一アバターを復元する。
  3. ネットワーク一時障害や復元失敗時も入室自体をブロックせず、デフォルトアバターで安全にプレイ継続できる。

---

## 完了条件

- [ ] `assets-server` にマイグレーション・`Assets.Profile` ドメイン・`ProfileController`（`GET/PUT/DELETE /api/v1/profile/equipped_avatar`、レート制限・所有者＆Grant 検証）が実装され、非所有者 `drive_node_id`・Grant 失効・削除済みノードに対する fail-closed 拒否を含む Elixir ConnCase テストが緑
- [ ] `client/app` で召喚アバターの Drive `put_back` → 別セッションでの `take_out` 召喚 → トリガー着用の往復テストが緑
- [ ] `client/app` でアバター着用 → `PUT` 永続化 → クライアント再起動／ワールド移動（Leave → 別ルーム Join）時の自動 `GET` 復元着用、および `AssetsOperatorGate` 停止中・ログアウト・会員切替・接続切替時のキャッシュ即時クリア＆遅着破棄テストが緑
- [ ] 復元失敗・ノード削除済み時にデフォルトアバターへ安全フォールバックし、入室や描画を阻害しないテストが緑
- [ ] 各変更ファイル 500 行以下・`mix format` / `mix test` / `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑
- [ ] [`assets-server.md`](../../../0_doc/architecture/assets-server.md)・[`05_assets_server.md`](../../../0_doc/architecture/current/05_assets_server.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) をコードと同一 PR で更新する

---

## 主変更境界

- `assets-server/priv/repo/migrations/` · `assets-server/lib/assets/profile/`（新設） · `assets-server/lib/assets_web/{router.ex,controllers/profile_controller.ex}`
- `client/app/src/api/`（`equipped_avatar` クライアント） · `client/app/src/inventory/` · `client/app/src/surface/desktop/{inventory_flow/,session_flow/}` · `client/app/src/prefs/operator/`
- [`assets-server.md`](../../../0_doc/architecture/assets-server.md) · [`05_assets_server.md`](../../../0_doc/architecture/current/05_assets_server.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1154](s-1154-avatar-trigger-radial-wear-and-acl.md) · [次: s-1156](s-1156-modular-avatar-unity-ndmf-exporter.md)
