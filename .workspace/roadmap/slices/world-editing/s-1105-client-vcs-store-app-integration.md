---
id: s-1105
slug: client-vcs-store-app-integration
status: planned
area: [client, assets, docs]
surface: [desktop, vr]
depends_on: [x00cd, x00ce, s-1101]
---

# s-1105 — `client/vcs-store` の `client/app` 結線と Spatial VCS 昇格・Commit / Push ワークフロー

> 対応 Issue: [#1105](https://github.com/FRICK-ELDY/alchemy/issues/1105)

**届ける結果（体感 1 文）:** Inventory / Drive 上の自作 Prefab を Spatial VCS リポジトリへ昇格し、`client/app` 内のローカルストアへコミットして `assets-server` へ直接 Push し版管理できる。

根拠: [asset-save-vcs-pipeline-plan.md](../../memo/asset-save-vcs-pipeline-plan.md)（Slice 5）· [x00cd](../x00cd-vcs-http-store.md) · [x00ce](../x00ce-grab-radial-drive-save.md) · [assets-vcs-draft.md](../../../0_doc/architecture/assets-vcs-draft.md)（§7.1・§18.6–7）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| **`assets-server` Prefab → VcsRepo 昇格 HTTP 公開**: `assets-server/lib/assets_web/` に `POST /api/v1/drive/nodes/:node_id/promote_vcs`（`:user_auth` + レート制限 + owner 限定、内部で既存 `Assets.Vcs.promote_prefab/2` を呼び `repo_id`・既定ブランチ・初期 `head_commit_hash` を返却、既に昇格済みなら冪等に既存 `repo_id` を返す）を追加し、`DriveController`（`drive_controller.ex` の `node_json/1`）の応答に既存の任意 `vcs_repo_id` を含める（未昇格は `null`、旧クライアント後方互換） | `clone` / `fetch` / `pull`・ブランチ切替／マージ UI・Diff ビューア・Fork / PR |
| **`client/vcs-store` の `HttpRemote` 境界強化と workspace 結線**: `client/vcs-store/src/remote.rs` の `HttpRemote` に `redirects(0)`（3xx リダイレクト時の Bearer JWT 漏えい防止・fail-closed 拒否）・接続／読み取りタイムアウト・`repo_id` の厳格なパスセグメント検証（`/`・`..`・`?`・`#`・制御文字拒否）を実装する。`client/Cargo.toml` の `[workspace.dependencies]` へ `alchemy-vcs-store = { path = "vcs-store" }`（同一 `MPL-2.0`・新規外部依存なし）を登録し、`client/app/Cargo.toml` から `alchemy-vcs-store = { workspace = true }` で参照する | SSH トランスポート、パスワード認証 Git、`market-server`（`:purchased` / License Token）連携 |
| ローカル `Store` の保存先パスを運営・会員境界 `(operator_id, account_sub)` ごとに分離（`s-965` 契約準拠、パストラバーサル拒否・旧データ自動移行なし）し、ログアウト・会員切替・接続先切替時に進行中ジョブの遅着結果を世代フェンスで破棄する | `shared-sim` 全 41 コンポーネントの独自 CBOR スキーマ刷新（初回結線は `subtree_v2` ペイロード blob + 参照資産 blob の `TreeChildSpec` 梱包で縦貫させる） |
| 対象の Drive Prefab / サブツリー（既存 `inventory/subtree_v2.rs` の v2 JSON ペイロードと参照 `blake3` 資産群）を決定論的な `TreeChildSpec` へ変換し、`alchemy_vcs_store::Store::{commit, push}` 経由で `assets-server`（昇格→`negotiate`→不足 blob `POST /api/v1/blobs`→`push`）へバックグラウンド送信する（描画／UI ループ非ブロック） | 複数ブランチの一括 Push、自動マージ、コンフリクト自動解消 |
| `s-1101` の Assets ランタイムゲートが停止中の場合・未認証・Grant 不足・不正な `repo_id`／ブランチ名の場合は fail-closed で昇格・Commit・Push を拒否する。本番エラー応答（`429 push_in_flight`・`409 cas_mismatch` / `not_fast_forward` / `frozen`・`404 not_found`・`422 author_mismatch` / `missing_blob`・`403` 非オーナー／protected branch・`413` body 超過・`VcsStoreError::{RemoteTipMismatch,TrackingUpdateFailed}`・3xx リダイレクト拒否）を明確に区別して UI ステータスへ表示し、JWT 等の秘密情報を画面・ログに出さない | Context Radial からのワンクリック自動 VCS Push（明示操作のみ） |
| Inventory 詳細領域に最小の VCS 操作 UI（未昇格 Prefab の「VCS 昇格」ボタン、昇格済み `repo_id`・ブランチ・コミットメッセージ入力・Commit / Push ボタン・状態／エラー表示；Desktop 優先、XR は既存 `InventoryPeerRequest` 同型の委譲境界）を配線し、既存の Context Radial Save → Drive（`x00ce`）および Room Save（`x00b7`）の動作を破壊しない | — |

## 完了条件

- [ ] `assets-server/lib/assets_web/{router.ex,controllers/{drive_controller.ex,vcs_controller.ex}}` に Prefab 昇格エンドポイント（owner 限定・冪等・非オーナー／非 Prefab 拒否）と `DriveController` 応答の `vcs_repo_id` が追加され、Elixir ConnCase テストが緑
- [ ] `client/vcs-store/src/remote.rs` の `HttpRemote` が `redirects(0)`・connect/read タイムアウト・`repo_id` パスセグメント検証を満たし、3xx 拒否・パストラバーサル拒否の単体テストが緑
- [ ] `client/Cargo.toml`（`[workspace.dependencies]`）および `client/app/Cargo.toml`（`workspace = true`）が `alchemy-vcs-store` をリンクし、新規外部依存なし・`cargo deny` 緑でビルドできる
- [ ] `client/app/src/vcs/`（例: `store_path.rs` / `convert.rs` / `worker.rs`）が二層分割・500 行以下で実装され、`(operator_id, account_sub)` 隔離・決定論的 `TreeChildSpec` 変換・非同期昇格／Commit／Push・世代フェンス遅着破棄を提供する
- [ ] `s-1101` Assets ランタイムゲート停止中・未認証・不正 `repo_id`／ブランチ名・`429 push_in_flight`・`409 cas_mismatch`/`not_fast_forward`/`frozen`・`404 not_found`・`422 author_mismatch`/`missing_blob`・`403`・`413`・`RemoteTipMismatch`・`TrackingUpdateFailed` の fail-closed 挙動と秘密非露出を自動テストで固定している
- [ ] Inventory 詳細 UI（Desktop + XR peer 委譲境界）から昇格・Commit・Push を起動し結果・エラーを表示できること、および既存の `take_out` / `put_back` / Context Radial Save が回帰しないことをテストで検証している
- [ ] `architecture/assets-server.md`・`architecture/client.md`・`architecture/trust-boundary.md`・`architecture/current/{05_assets_server,09_client_workspace,10_client_app}.md`（`vcs-store` の `app` 依存矢印と昇格ルート追加を含む）をコードと同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`mix format` / `mix test` / `cargo fmt` / `clippy --all-targets -D warnings` / 全関連テストが通る

## 主変更境界

- `assets-server/lib/assets_web/{router.ex,controllers/{drive_controller.ex,vcs_controller.ex}}`
- `client/Cargo.toml` · `client/app/Cargo.toml` · `client/vcs-store/src/remote.rs`
- `client/app/src/vcs/`（新設: ローカルストア隔離・`subtree_v2` → `TreeChildSpec` 変換・非同期昇格／Commit／Push ワーカー）
- `client/app/src/inventory/` · `client/app/src/surface/desktop/inventory_flow/` · `client/app/src/system_ui/dash/inventory.rs`
- [`assets-server.md`](../../../0_doc/architecture/assets-server.md) · [`client.md`](../../../0_doc/architecture/client.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) · [`05_assets_server.md`](../../../0_doc/architecture/current/05_assets_server.md) · [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/asset-save-vcs-pipeline-plan.md) · 前: [x00cd](../x00cd-vcs-http-store.md) · [x00ce](../x00ce-grab-radial-drive-save.md) · [s-1101](../onboarding/s-1101-assets-pre-connect-operator-verification.md)
