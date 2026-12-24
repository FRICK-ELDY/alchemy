---
id: s-1101
slug: assets-pre-connect-operator-verification
status: planned
area: [client, assets, docs]
surface: [desktop, vr]
depends_on: [s-966, s-993]
---

# s-1101 — `assets-server` を含む 3 サービス接続前運営照合（Auth / World / Assets）の統合

> 対応 Issue: [#1101](https://github.com/FRICK-ELDY/alchemy/issues/1101)

**届ける結果（体感 1 文）:** 保存済み資格やアセット要求を送る前に、Auth・World だけでなく Assets も同じ運営 ID を名乗っているかを自動で照合し、別運営の Assets URL が混ざった誤設定や差し替えを通信前に fail-closed で止められる。

根拠: [asset-save-vcs-pipeline-plan.md](../../memo/asset-save-vcs-pipeline-plan.md)（Slice 1）· [s-966](s-966-pre-connect-operator-verification.md) · [s-993](s-993-connection-status.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/api/operator/` の接続前照合（`verify_pre_connect` / `evaluate_pre_connect` / `async_restore`）を Auth・World に加えて設定済み `assets_url` の `GET /api/v1/operator` まで拡張し、3 サービス並列・各 3 秒タイムアウト・`redirects(0)`・16 KiB 上限で照合する | 機械的な DNS / ドメイン所有権の自動検証、`/.well-known/` 登録、外部フェデレーション Assets の自動発見・受入れ |
| `PreConnectDecision::Verified` は Auth / World / Assets の 3 者すべてが `200`・`schema_version == 1`・`operator_id` 三者一致・保存済み `operator_id` 一致を満たすときだけ返す。いずれか 1 サービスの `operator_id` 食い違い・未知 `schema_version`・`3xx` リダイレクトは **不一致**、`404`（旧 Assets サーバー含む）・保存済み `operator_id` 未記録・カスタム手動入力での空 `assets_url`（未設定）は **未確認**（障害 `ConnectionFailed` とは区別）、タイムアウト／`5xx`／`429`／接続不能は **障害** の 3 区分で分類する | 手動ログインを照合完了まで待たせること（手動ログインは既存どおり非ブロック） |
| **永続停止とランタイム停止ゲートの明確分離**: `OperatorMismatchRecord`（`auth_url` キー永続 halt）および `AffiliationState::OperatorMismatch` は既存どおり保存済み運営 ID との所属矛盾（`SavedOperatorDisagree`）に限定して明示リセットで解除する。一方、`assets_url` 単独の別運営不一致・`3xx`・未知 `schema_version` を含むすべての `Mismatch` 結果および未設定空 `assets_url` では、`SharedState` 側の世代付きランタイムゲート（`AssetsOperatorGate`：`(auth_url, world_url, assets_url)` スコープ）が `api/assets_fetch/`（`thumbnail.rs` 含む）・`inventory/`（および後続 `s-1105` の VCS 送信）への自動 Bearer 送信を fail-closed 抑止する。`assets_url` を正常値へ変更または再照合が `Verified` に回復すればランタイムゲートは即座に解除され、`auth_url` 側に永続停止が残留しない | 接続履歴全件へのバックグラウンド自動プローブ、サーバー側 `GET /api/v1/operator` の応答スキーマ変更 |
| `ConnectionStatusState`（`s-993`）・`SharedDashLogic`（Desktop / XR 同期）・`PreConnectProbeOutcome`（`scene/shared_state/state.rs`）のスコープキーを正規化 `(auth_url, world_url, assets_url)` へ拡張し、Step1 / Step2 ステータスカードに Assets 側の不一致・未確認・障害を明示表示しつつ、明示「再試行」（`RetryConnectionProbe`）と遅着応答破棄（`(auth_work_epoch, pre_connect_probe_gen, status_generation, auth_url, world_url, assets_url)` 照合）を維持する。障害・未確認では保存済み資格を削除しない | 複数運営間のクロスドメイン Assets 認可（P2+ 連合） |

## 完了条件

- [ ] `client/app/src/api/operator/{mod.rs,fetch.rs,async_restore/}` が Auth / World / Assets の 3 並列 `GET /api/v1/operator` 照合に対応し、3 秒タイムアウト・`redirects(0)`・16 KiB ボディ上限・URL 非追従・空 `assets_url` の未確認（未設定）分類を満たしている
- [ ] `OperatorMismatchRecord`（`SavedOperatorDisagree` 永続 halt）と `SharedState` 側の世代付きランタイム Assets 送信停止ゲート（`(auth_url, world_url, assets_url)` スコープ）が分離され、`assets_url` のみ不一致・`3xx`・未知 `schema_version` でも `api/assets_fetch/`（`thumbnail.rs` 含む）・`inventory/` の自動 Bearer 送信が抑止され、かつ `assets_url` 修正後に `auth_url` の永続停止が残留しないことを自動テストで固定している
- [ ] `PreConnectProbeOutcome`（`scene/shared_state/state.rs`）・`ConnectionStatusState`・`SharedDashLogic`・`surface/desktop/session_flow/` が正規化 `(auth_url, world_url, assets_url)` の世代フェンス・3 区分表示・`RetryConnectionProbe`・XR 同期に対応している
- [ ] 単体テストで以下を網羅して緑：
  - 3 者一致（`Verified`）
  - Assets のみ別 `operator_id`・未知 `schema_version`・`3xx` リダイレクト（`Mismatch`、ランタイム Assets Bearer 停止・`auth_url` 永続 halt 非汚染）
  - Auth/World の `SavedOperatorDisagree`（`Mismatch`、永続 halt＋ランタイム Assets Bearer 停止）
  - Assets が `404`（`operator_not_configured` / 旧サーバー汎用 `404`）または空 `assets_url`（`Unconfirmed`、資格非削除・障害と区別）
  - Assets のタイムアウト・`5xx`・`429`・接続不能（`Failure`、資格非削除・不一致と区別）
  - `assets_url` のみ変更（A→B→A 含む）時の遅着応答破棄とランタイムゲート再評価
- [ ] `architecture/client.md`・`architecture/trust-boundary.md`・`architecture/current/10_client_app.md`（および必要なら `05_assets_server.md`）をコードと同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy --all-targets -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/api/operator/{mod.rs,fetch.rs,gate.rs,async_restore/,tests.rs}`
- `client/app/src/scene/shared_state/state.rs` · `client/app/src/prefs/operator/` · `client/app/src/surface/desktop/session_flow/`
- `client/app/src/system_ui/dash/state/{connection_status.rs,shared_logic.rs}` · `client/app/src/system_ui/dash/connection_status_i18n.rs`
- `client/app/src/api/assets_fetch/{mod.rs,thumbnail.rs}` · `client/app/src/surface/desktop/inventory_flow/gates.rs`
- [`client.md`](../../../0_doc/architecture/client.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/asset-save-vcs-pipeline-plan.md) · 前: [s-966](s-966-pre-connect-operator-verification.md) · [s-993](s-993-connection-status.md) · 次: [s-1105](../world-editing/s-1105-client-vcs-store-app-integration.md)
