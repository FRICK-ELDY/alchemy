# Alchemy 連合ラボ設計案 — Docker で二つの運営環境を作り、miniPC へ広げる

2026-12-22 · 検討用。専用 Compose、起動スクリプト、DNS、証明書はこのメモでは作成・変更しない。実在する構成と、これから作るものを分けて記す。

親：[連合計画](federation-plan.md) · 所属の扱い：[連合 ID 設計](federation-identity-plan.md) · 同じ機材を使う：[計測カタログ](measurement-catalog.md)

**Docker 1 台に A と B を同時に置ける。** 最初は作業用 PC だけで二つの環境を起動し、同名の会員と部屋が混ざらないことを確かめる。次に miniPC へ A を置いて有線 LAN の実測をする。実ドメインは最後まで不要。普段の開発と、外部公開を別作業にする。

## 1. 今すぐ確認できること

Windows の作業用 PC で Docker Desktop を Linux コンテナモードにし、リポジトリ直下の PowerShell で確認する。以下は既存構成を調べるだけで、コンテナを作成・停止しない。

```powershell
docker compose version
docker compose ls
docker compose -f docker-compose.dev.web-guest-room.yml config --services
docker ps --format "table {{.Names}}\t{{.Ports}}"
docker system df
```

確認事項は Compose が使えるか、既存のサービス名、使用中のポート、空きディスク。Docker Desktop の CPU・メモリ割当も記録する。miniPC は OS、CPU アーキテクチャ、RAM、SSD 空き、Docker 対応、有線接続の可否だけを先に確認する。CPU アーキテクチャが違えば各機で対応イメージを使い、エミュレーションの結果を性能基準にしない。

**現状で避けたい操作**：日常用 Compose や E2E 用 YAML をそのまま `-p` だけ変えて 2 回起動すること。以下の仕組みはプロジェクト名だけでは分離できない。

- [日常 Auth](../../../auth-server/docker-compose.yml)・[World](../../../world-server/docker-compose.yml)・[Assets](../../../assets-server/docker-compose.yml)は公開ポート固定。`host.docker.internal:4002` などが日常の拠点を指す。`.:/app` でホスト側の同じソース配下を共有し得る。
- [E2E](../../../docker-compose.e2e.yml)は内部名で接続できる一方、ネットワーク名 `alchemy-e2e`、ホスト側ポート、ソースのマウントが固定。テストのためにこのファイルを改変しない。
- [Web Guest 実ルーム用](../../../docker-compose.dev.web-guest-room.yml)のサービス名、ループバック限定、用途別ボリューム、起動待ちは参考になる。ただし固定ポート、専用 TLS ファイル、ゲスト用の設定があるので、これもそのまま複製しない。

参考：[Docker Compose のプロジェクト名](https://docs.docker.com/compose/how-tos/project-name/)・[内部ネットワークとサービス名](https://docs.docker.com/compose/how-tos/networking/)。プロジェクト名は Docker 資源を整理する単位で、相互に信用できない運営者を隔離する仮想マシンではない。

## 2. 作業 PC での完成形

一つの専用 Compose テンプレートから、`alchemy-lab-a` と `alchemy-lab-b` を別プロジェクトとして生成する。初期はネイティブ Desktop だけ。各プロジェクトに `postgres`、`auth`、`world`、`assets`、`zenohd` の 5 サービス。Client と計算用 `host-server` は従来通り Windows 側で動かす。Web Guest・R2・課金・外部メールは初回に含めない。

### 外側：Windows の Client が選ぶ接続先（提案値）

- **A / FRICK Lab A / `a.example`**：Auth `http://127.0.0.1:4202`、World `http://127.0.0.1:4203`、Assets `http://127.0.0.1:4204`、Relay `tcp/127.0.0.1:7647`。
- **B / FRICK Lab B / `b.example`**：Auth `http://127.0.0.1:4302`、World `http://127.0.0.1:4303`、Assets `http://127.0.0.1:4304`、Relay `tcp/127.0.0.1:7747`。
- すべてホスト側を `127.0.0.1` に明示的に束縛。上の代表名はテスト用表示で、DNS 解決しない。DB は外部に出さない。候補ポートが使用中なら起動前に止めて別の設定値を選び、他用途のサービスは停止しない。

初回の HTTP / TCP はループバック内の既存ローカル開発相当で、テスト専用データのみ。認証・署名・部屋の検証は維持する。LAN・公網へそのまま転用しない。

### 内側：Docker 内で完結する接続

両プロジェクトで同じサービス名と内部ポートが使える。例えば A の Windows 側 `4202` と B の `4302` はそれぞれ自分の `auth:4002` に転送される。コンテナ内の `127.0.0.1` はそのコンテナ自身であり、隣のサービスではない。

- Auth → 自分の `postgres:5432`。関係変更の通知先 `WORLD_INTERNAL_URL` は `http://world:4003`。
- World → `AUTH_INTERNAL_URL` は `http://auth:4002`、`AUTH_JWKS_URL` は `http://auth:4002/.well-known/jwks.json`、`ASSETS_JWKS_URL` は `http://assets:4004/.well-known/jwks.json`。ローカルの `ZENOH_CONNECT` は `tcp/zenohd:7447`。
- Assets → 同じ Auth の JWKS、`WORLD_BASE_URL` は `http://world:4003`、`WORLD_JWKS_URL` は `http://world:4003/.well-known/jwks.json`。初回の保管先は自分のローカル CAS。
- `zenohd` → 各拠点に 1 台。[ローカル設定](../../../relay-server/config.json5)では multicast 探索が有効。専用ラボでは明示接続だけにし、ルーター同士をブリッジしない。A と B に同じ `room_id` を置いても通信が混ざらないことを確認。
- 既定ネットワークはプロジェクト別。固定の `container_name`、共有 `external` ボリューム、共通のネットワーク `name:`、ホストネットワークは使わない。将来の連合用接続も DB や内部 API のネットワークを丸ごとつながない。

## 3. 二重起動の前に分けるもの

**共用してよいものはソースの版と読み取り専用のビルド成果物。運営の状態は共用しない。**

1. **データ**：各プロジェクトの名前付きボリュームで `postgres_data`、`auth_data`、`world_data`、`assets_data` を確保。World の SQLite、Assets の SQLite・CAS はそれぞれ `/var/lib/alchemy` 以下の専用領域。ディレクトリ名が同じでもコンテナごとに別ボリュームを割り当てる。
2. **鍵と運営設定**：Auth JWT、World Room Token、Assets SpawnTicket 等は拠点ごとに別生成・永続化。内部サービスの資格、後続の TLS / CA も拠点別。運営 ID は 1 拠点に一つ。鍵・DB・CAS・`.env` をビルド入力やイメージに含めない。[既存 Auth Dockerfile](../../../auth-server/Dockerfile)の `priv` コピーを考慮し、実行時のマウントだけに頼らず、ラボ用ビルド入力からローカルの生成物を除外する。
3. **開発設定の実効性**：[Auth runtime](../../../auth-server/config/runtime.exs)の `JWT_PRIVATE_KEY_PATH` と `JWT_ISSUER` の読取りは本番ブロック内。開発用 `AUTH_DEV_GUEST_ROOM` には専用鍵パスの先例があるが、Web Guest 設定に依存させない。Auth と [World](../../../world-server/config/runtime.exs)の内部資格も dev で拠点別に設定できるか確認し、足りない設定は専用の対応を先に行う。環境変数を並べただけでは分離完了にしない。
4. **端末**：A/B ごとに別の PowerShell で `AUTH_URL`、`WORLD_URL`、`ASSETS_URL`、`ZENOH_CONNECT`、`ALCHEMY_CLIENT_PREFS_DIR`、`ALCHEMY_REFRESH_VAULT_PROFILE` を指定する。設定フォルダと OS 資格情報の両方が必要。[既存スクリプト](../../../.scripts/web-guest-room.ps1)の `ClientEnv` と [Vault の命名制約](../../../client/app/src/api/refresh_vault.rs)を参考に `lab-a` / `lab-b` とする。TLS 利用時は `RELAY_MTLS_WORK_DIR` も別。日常のログイン情報・接続先を継承しない。
5. **証拠**：各拠点で再起動の前後に運営 ID と公開鍵の識別情報が維持され、A と B で異なることを確認する。記録は一致・不一致と実験用ラベルだけでよい。認証情報や展開済み Compose 全文を記録票に貼らない。

## 4. 実装後の操作イメージ

次は**未作成のファイルを使う設計例**。今すぐ実行するコマンドではない。将来 `docker-compose.dev.federation.yml` と `.scripts/federation-lab.ps1` を用意し、日常用・CI 用には手を入れずに済むようにする。

```powershell
# リポジトリ直下。提案する操作名
.\.scripts\federation-lab.ps1 -Action Check  -Site Both
.\.scripts\federation-lab.ps1 -Action Up     -Site Both
.\.scripts\federation-lab.ps1 -Action Health -Site Both
# 別の新しい PowerShell で A 用。B 用の窓では -Site B
.\.scripts\federation-lab.ps1 -Action ClientEnv -Site A
.\client\target\release\client.exe
# B だけを止める。A と日常環境には触れない
.\.scripts\federation-lab.ps1 -Action Down -Site B
```

- `Check`：対象プロジェクト名、Compose の構成、ポート、書込み先、鍵の保存先、端末プロファイルの重なりを確認。秘密値は表示しない。入力は A / B / Both のみに限定。
- `Up`：`-p alchemy-lab-a` または `-p alchemy-lab-b`、拠点別の設定ファイル、同じ専用 YAML を必ず組で渡す。共通ビルドは一度。版を固定したイメージを使い、片方の更新で他方が勝手に更新されないようにする。初回は A だけ動作確認してから B。DB → Auth → Assets → World の準備待ちに上限を設け、相互に起動待ちし続けないようにする。
- `Health`：各 `/ready`、公開鍵の拠点別の一致関係、Relay の疎通を確認。続く機能試験でログイン→入室→入力→Frame を確認する。HTTP 200 や TCP 接続だけで「連合できた」としない。
- `ClientEnv`：対象は A または B のみ。現在のシェルと子プロセスだけを設定し、システム全体の環境変数や通常の資格情報ストアを変更しない。Client のビルドは別作業。
- `Down`：対象プロジェクトだけ停止、ボリュームは残す。初版に全削除操作を設けない。失敗時に既存 DB や鍵を自動生成し直さない。再起動後に同じ所属と保存内容を確認する。

## 5. 試験手順 — 先に「混ざらない」、次に「つながる」

### 5.1 連合 OFF

1. A を起動。テスト会員 `alice`、部屋 `studio`、赤い箱を保存。A の Client を終了。
2. B を起動。B に同名の会員と部屋を用意して青い球を保存。A の赤い箱、会員情報、所持品が現れない。両者が同じアセットを使う場合も保管と権限は独立。
3. A/B の別プロファイルで同時参加。A だけで移動・編集しても B の表示、Presence、保存内容に変化なし。B を停止し、A で再入室・保存できる。B の再起動後は青い球が残る。逆方向でも確認。
4. 次に同一 Client の接続先切替で A→B→A。記憶ログイン、表示名の切替、同名部屋の履歴を確認。別プロファイルでの成功だけでは通常の切替の安全性を証明できない。

### 5.2 案内だけ ON

最初は B が A に紹介する専用展示 1 件だけ。B の通常の個人向け一覧を外部公開しない。管理者が許可した案内用の出口と入口だけを接続し、A が B の一覧を取得する。実験用のローカル経路を公網向けの例外設定にしない。

掲載→取得→表示→撤回→非表示を一周。紹介対象外は表示されない、案内から入室権限を得ない、B が停止しても A の一覧は止まらないことを確認。逆向きの許可は自動で増やさない。詳細は[連合計画 §5–7](federation-plan.md)。

## 6. 物理 2 台への移行と実ドメイン

### 段階 A：普段の開発は作業 PC で完結

両拠点を常時起動しなくてよい。普段は変更する B だけ、比較・隔離試験のときに A を追加。PC が重いときはビルドを先に終え、同時ビルドと実測を重ねない。Docker の CPU・メモリ・ディスクのピークを控え、miniPC に必要な余裕を判断する。

### 段階 B：miniPC は安定版 A、作業 PC は開発版 B

最初は合成データで新規構築し、別運営 ID にする。元の A を引き継ぐ必要がある場合だけ、元環境を停止し、整合するバックアップから移す。両方に同じ運営 ID を同時に持たせない。初回は両機同一版、その後 B だけを更新して互換性を調べる。

ループバックは他の PC から届かない。LAN 段階は専用の接続経路、許可した端末、HTTPS と Relay の TLS / mTLS・ACL を準備してから。DB や `/internal/*` は外に出さない。準備前は各機のローカル試験に留める。miniPC の GPU で VR を実行する必要はない。

**通信計測の日は別配置**：連合とは切り離し、作業 PC と miniPC の計測プロセスを同じ一つの試験用 Relay に接続する。A と B の Relay を直結する必要はない。単体の往復と実ルームの計測を分ける。[Zenoh 試験票](measurement-catalog.md)へ。

### 段階 C：必要になってから公網試験

`frick-eldy.com` は[公式の既定接続先](../../../client/app/src/prefs/operator/endpoints.rs)を既に持つ。`frick96.com` も既存利用を確認する。両方とも既存サイト・公式接続先は変更せず、管理権と用途を確認した後、候補 `world.lab.frick-eldy.com` / `world.lab.frick96.com` のような専用名を検討する。**本案で DNS 設定済み・公開可能とは扱わない。**

最初の外部実験は案内専用 HTTPS だけで足りる。開発用 Compose、テスト会員、ローカル用 Relay を直接公開しない。訪問を始める段階で別途、認証、配布、通信、規約、通報、停止と復旧を審査する。ドメインが二つあっても管理者が一人なら「二拠点の再現試験」。別運営者との実証は、相手が独立して構築・停止できて初めて成立する。

## 7. 最初の着手単位

まず **A だけを日常環境から分離して起動し、停止・再起動しても会員、世界、鍵が維持される**ところまで。次に同じテンプレートで B を増やし、§5.1 を通す。ここまでは連合 API も実ドメインも不要。採用後の進捗・結果は[ロードマップ規則](../README.md)に従って該当スライスに置く。
