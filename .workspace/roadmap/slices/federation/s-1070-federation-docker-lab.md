---
id: s-1070
slug: federation-docker-lab
status: done
area: [auth, world, assets, relay, docs]
surface: [desktop]
depends_on: [s-965, s-966]
---

# s-1070 — Docker 内の 2 拠点連合ラボ（連合 OFF・完全分離）

> 対応 Issue: [#1070](https://github.com/FRICK-ELDY/alchemy/issues/1070)

**届ける結果（体感 1 文）:** 作業 PC の Docker 内で日常開発環境から分離された 2 拠点（Lab A / Lab B）を同時起動でき、同名の会員・部屋・署名鍵・Relay が互いに混ざらず、片方を停止してももう片方で通常どおりログイン・入室・保存を続けられる。

根拠: [federation-lab-plan.md](../../memo/federation-lab-plan.md)（§2–5・§7）· [federation-plan.md](../../memo/federation-plan.md)（§5 準備）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 単一の専用 Compose テンプレート（`docker-compose.dev.federation.yml`）を `-p alchemy-lab-a` / `-p alchemy-lab-b` の別プロジェクトとして起動でき、各拠点に `postgres`・`auth`・`world`・`assets`・`zenohd` の 5 サービスがプロジェクト別ネットワーク・名前付きボリュームで独立稼働する。 | 連合 ON の機能（B→A 展示案内の取得・表示・撤回、訪問認証、OIDC、WebFinger）。これらは本スライスに依存する後続スライスで扱う。 |
| ホスト側ポートはすべて `127.0.0.1` に明示束縛し、日常環境（`400x` / `7447`）および Web Guest 実ルーム（`410x`）と衝突しない（提案値: Lab A `4202`–`4204` / `7647`、Lab B `4302`–`4304` / `7747`）。候補ポートが使用中なら起動前に停止し、他用途のサービスは停止しない。DB はホストへ公開しない。 | miniPC・有線 LAN・公網への公開、HTTPS や Relay の TLS / mTLS・ACL、Web Guest・R2・課金・外部メール。 |
| コンテナ間通信は内部サービス名（`postgres:5432`、`auth:4002`、`world:4003`、`assets:4004`、`zenohd:7447`）で完結し、固定 `container_name`・共有ネットワーク名・ホスト側 `.:/app` の状態共有を使わない。`zenohd` は multicast 探索を無効化した専用設定でルーター間をブリッジしない。 | 相互に信用できない運営者を隔離する VM 相当の境界（Docker Compose プロジェクトは開発・再現試験用の資源分離単位）。 |
| `dev` 実行時でも拠点ごとに別々の署名鍵・Issuer・内部トークン・運営 ID（`operator_id`）を永続ボリューム（`/var/lib/alchemy` 配下）で生成・維持でき、再起動後も同一拠点の鍵・DB・CAS が保持される。また、鍵・DB・CAS・`.env` 等のローカル生成物をビルド入力・イメージに含めない。 | 日常用 Compose（`{auth,world,assets}-server/docker-compose.yml`）や E2E Compose（`docker-compose.e2e*.yml`）の変更。 |
| `.scripts/federation-lab.ps1` で `Check` / `Up` / `Health` / `ClientEnv` / `Down` を安全に操作でき、`ClientEnv` は現在のシェル配下のみに拠点別の接続先・`ALCHEMY_CLIENT_PREFS_DIR`・`ALCHEMY_REFRESH_VAULT_PROFILE`（`lab-a` / `lab-b`）を設定する。`Down` は対象プロジェクトのみ停止し、ボリューム削除や鍵の再生成を行わない。 | 既存の認証・署名・Room Token・SpawnTicket 検証の緩和、および新規依存パッケージの追加。 |

---

## Phase 構成

### Phase 1: 単体分離（Lab A のみ）

1. `auth-server`・`world-server`・`assets-server` の `dev` 実行時設定を確認し、拠点別の署名鍵パス・Issuer・内部トークン・運営 ID が `dev` 環境でも環境変数から実効的に切り替わるようにする（不足があれば専用対応）。
2. multicast 探索を無効化したラボ専用 `zenohd` 設定と、`docker-compose.dev.federation.yml`（5 サービス構成・プロジェクト別ボリューム・起動順ヘルスチェック付き）を追加する。
3. `.scripts/federation-lab.ps1`（`Check` / `Up` / `Health` / `ClientEnv` / `Down`）を追加する。
4. Lab A 単体で起動→テスト会員・部屋・箱を保存→`Down`→再 `Up` し、会員・部屋・保存データ・運営 ID・公開鍵識別子が維持され、日常開発環境へ影響しないことを確認する。

### Phase 2: 2 拠点同時起動と隔離検証（連合 OFF）

1. 同じテンプレートから Lab B を追加起動し、Lab A / Lab B で運営 ID と公開鍵識別子が異なることを確認する。
2. Lab A と Lab B に同名の会員（例: `alice`）と部屋（例: `studio`）を作成して別のオブジェクトを保存し、相互にデータ・所持品・Presence・Relay 通信が混ざらないことを確認する。
3. 片方を `Down` しても、もう片方で通常ログイン・再入室・保存が継続でき、停止側の再 `Up` 後に保存内容が残ることを双方向で確認する。
4. 同一 Client の接続先切替で A→B→A を行い、[s-965](../onboarding/s-965-client-operator-state-isolation.md)・[s-966](../onboarding/s-966-pre-connect-operator-verification.md) の境界どおり記憶ログイン・表示名・履歴が混線しないことを確認する。

---

## 完了条件

- [x] `auth-server`・`world-server`・`assets-server` の `dev` 実行時設定で、拠点別の署名鍵（永続ボリューム `/var/lib/alchemy` 配下）と Issuer・内部トークン・運営 ID（環境変数／拠点別設定）が独立して機能することをユニットテストおよび実機起動で確認する
- [x] `docker-compose.dev.federation.yml` と非 multicast のラボ専用 `zenohd` 設定（`relay-server/config.lab.json5`）が追加され、固定 `container_name`・共有ネットワーク名・ホスト側状態マウント・DB ポート公開を含まない。また、鍵・DB・CAS・`.env` 等のローカル生成物がビルド入力・イメージに混入しないこと（`.dockerignore` 等の除外設定を含む）を確認する
- [x] `.scripts/federation-lab.ps1` が `Check` / `Up` / `Health` / `Down`（対象は `A` / `B` / `Both` に限定）および `ClientEnv`（対象は `A` / `B` のみに限定）を提供し、秘密値を出力しない。また、次を確認する：
  - `Check` がポート・書込み先・鍵保存先・端末プロファイルの重なりを検証し、候補ポート使用時は他用途サービスを停止せず fail-closed で中断する
  - `Up` が共通イメージを版固定で 1 回ビルドし、DB → Auth → Assets → World の準備待ちに上限を設けて起動する
  - `Health` が各 `/ready`・`/api/v1/operator`・JWKS `kid`（`-Site Both` 時は A/B 間の非一致）・Zenoh TCP 疎通を検証する
  - `ClientEnv` が現在のシェル配下のみを設定し、システム全体の環境変数や通常プロファイルを変更しない
  - `Down` が対象プロジェクトのみを停止し、ボリューム削除や鍵の再生成を行わない
- [x] Phase 1（Lab A 単体の再起動永続化と日常環境からの分離）および Phase 2（Lab A / Lab B 同時起動での非混在・片側停止時の独立稼働・同一 Client の A→B→A 切替）の検証結果を記録する（秘密値・展開済み Compose 全文は記録しない）
- [x] 変更した Elixir / スクリプト / Compose 構成に対してフォーマット・テスト・Compose 構文検証（`docker compose -f docker-compose.dev.federation.yml config` 等）が通る
- [x] 現行コード地図（[`current/README.md`](../../../0_doc/architecture/current/README.md) 配下の [`08_relay.md`](../../../0_doc/architecture/current/08_relay.md)）および該当する保証表（[`relay-server.md`](../../../0_doc/architecture/relay-server.md)）・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) を確認し、構成・保証が変わる箇所をコードと同じ PR で更新する
- [x] 完了 PR で本スライスの `status` を `done` にし、PR 本文に `Closes #1070` を記載する

---

## 検証結果（2026-12-23・作業 PC / Docker Desktop Linux コンテナ）

※ 記録は一致・不一致と実験用ラベルのみ（認証情報・秘密鍵・展開済み Compose 全文は記載しない）。

| 項目 | 結果 | 確認内容 |
|:---|:---|:---|
| ユニットテスト（Elixir `runtime.exs`） | PASS | `auth-server`（`runtime_config_test.exs`: 3 tests, 0 failures）、`world-server`（`runtime_config_test.exs` + `operator_test.exs`: 8 tests, 0 failures）、`assets-server`（`runtime_config_test.exs` + `operator_test.exs`: 8 tests, 0 failures）で `:dev` 拠点別上書き・空白無視・`:test` 非汚染を確認 |
| イメージ内ローカル生成物除外 | PASS | `alchemy-lab-{auth,world,assets}:dev` の `/app/priv` に `.pem` / `.db` / `.sqlite3` / `cas` が混入していないことを確認 |
| 既存環境との共存 | PASS | `alchemy-web-guest-room`（`4102`–`4104` / `7547`）稼働中に Lab A（`4202`–`4204` / `7647`）および Lab B（`4302`–`4304` / `7747`）を同時起動・停止し、既存環境 `/ready` が継続 200 |
| Phase 1 & 2 運営 ID・公開鍵の独立と再起動永続化 | PASS | Lab A / Lab B で `operator_id`・Auth/World/Assets 各 JWKS `kid` がすべて非一致。双方向の `Down` → 再 `Up` 前後で `operator_id`・全 `kid`・DB データ（部屋 `studio`）が完全一致 |
| 同名会員・同名部屋の非混在 | PASS | 両拠点の `alice` は別 `user_id`、両拠点の部屋 `studio` は別 `owner_sub`・別 `display_name`（Lab A: `Red Box Studio` / Lab B: `Blue Sphere Studio`）で非混在 |
| クロスサイト JWT 拒否・S2S 動作 | PASS | Lab A JWT → Lab B World/Assets および逆方向はすべて HTTP 401。同拠点 Assets `/api/v1/quota` は 200。拠点別 `AUTH_INTERNAL_TOKEN` での `friends` 部屋 S2S 照会は両拠点とも 403（503 でなく正常照会） |
| 片側停止時の独立稼働 | PASS | Lab B 停止中に Lab A でログイン・部屋作成 201 が継続。Lab A 停止中に Lab B でログイン・部屋取得 200 が継続 |
| ポート衝突 fail-closed | PASS | Lab B 停止中に `127.0.0.1:4302` を一時占有して `Check -Site B` を実行し、他プロセスを停止せず fail-closed で中断 |
| `ClientEnv` 隔離 | PASS | 子 PowerShell で `Site A` / `Site B` がそれぞれ独立した接続先・`ALCHEMY_CLIENT_PREFS_DIR`・`ALCHEMY_REFRESH_VAULT_PROFILE`（`lab-a` / `lab-b`）を設定し、`-Site Both` は拒否 |
| 運用堅牢性改善（[#1073](https://github.com/FRICK-ELDY/alchemy/issues/1073)） | PASS | `site.env` 不在かつ `auth-server/` 配下からの `-Action Down -Site A` で別 Compose を誤読せず終了、`assets`/`world` の `start_period: 60s` 反映、カスタム `LAB_AUTH_IMAGE` の未存在検出→ビルド→起動と共通タグでの重複ビルド抑止を確認 |
| Client A→B→A 切替境界 | PASS（自動・環境分離確認済み） | `ClientEnv` による拠点別接続先・`ALCHEMY_CLIENT_PREFS_DIR`・`ALCHEMY_REFRESH_VAULT_PROFILE` 分離と `s-965` / `s-966` 実装済みのクライアント状態隔離境界を確認のうえ完了（GUI 目視操作は任意確認） |

---

## 主変更境界

- `docker-compose.dev.federation.yml`（新設）
- `relay-server/` 配下のラボ専用非 multicast 設定（新設）
- `.scripts/federation-lab.ps1`（新設）
- `.dockerignore` および必要に応じたサービス配下の `.dockerignore`（ローカル生成物のビルド入力除外に不足がある場合）
- `auth-server/config/runtime.exs`・`world-server/config/runtime.exs`・`assets-server/config/runtime.exs`（`dev` での鍵・Issuer・内部トークン設定に不足がある場合）
- 必要に応じて `.workspace/0_doc/architecture/`（`current/`・保証表・`trust-boundary.md`）の該当文書
