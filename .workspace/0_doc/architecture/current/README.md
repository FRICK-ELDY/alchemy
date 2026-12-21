# AlchemyEngine — 現行実装のコード繋がり（フォルダ粒度）

> **ステータス**: コード実態ベース（`overview.md` の目標設計とは別物）  
> **対象外**: 未実装の `market-server` / Billing、インフラ運用ドキュメントなど。Dual-AST Kernel は実装済み（[12_shared_sim.md](12_shared_sim.md)）

コード以外は見ず、リポジトリ上のフォルダと依存・実行時接続だけを俯瞰→深掘りする。  
粒度は `overview.md` と同様に **フォルダ／クレート／`lib` 配下モジュール群** を単位にする。

---

## 読み順（浅い → 深い）

| # | 文書 | 粒度 |
|:---|:---|:---|
| 0 | 本 README（L0） | リポジトリ全体の箱 |
| 1 | [01_repo_map.md](01_repo_map.md) | トップレベルフォルダの役割と依存 |
| 2 | [02_runtime_flows.md](02_runtime_flows.md) | HTTPS / JWKS / Zenoh / IPC の実行時矢印 |
| 3 | [03_shared.md](03_shared.md) | `shared/*` Elixir 共通 |
| 4 | [04_auth_server.md](04_auth_server.md) | `auth-server/lib` |
| 5 | [05_assets_server.md](05_assets_server.md) | `assets-server/lib` |
| 6 | [06_world_server.md](06_world_server.md) | `world-server/lib` |
| 7 | [07_protocol.md](07_protocol.md) | `protocol/` |
| 8 | [08_relay.md](08_relay.md) | `relay-server/` + `relay-agent/` + `wt-gateway/` |
| 9 | [09_client_workspace.md](09_client_workspace.md) | `client/` Cargo workspace |
| 10 | [10_client_app.md](10_client_app.md) | `client/app/src` |
| 11 | [11_host_server.md](11_host_server.md) | `client/host-server/src` |
| 12 | [12_shared_sim.md](12_shared_sim.md) | `client/shared-sim/src` |

---

## L0 — リポジトリ全体（箱だけ）

実装済みのフォルダ・ライセンス層・ビルド依存は [01_repo_map.md](01_repo_map.md)、実行時のつながりは [02_runtime_flows.md](02_runtime_flows.md) を参照。入口には依存や接続の図を重ねて置かない。

---

## この地図を更新するとき

次の事実を足す・変える・消す PR は、**その事実を持つ文書をコードと同じ PR で更新する**。概要に詳細を転記せず、必要なら更新先へリンクする。一つの変更が構成と保証の両方を変える場合は、それぞれの正本を更新する。

| 変わる事実 | 更新先 |
|:---|:---|
| トップレベルフォルダの役割・主要なビルド依存 | [01_repo_map.md](01_repo_map.md) |
| `client/` 内のクレートや依存、`shared/` 内のパッケージや取り込み先 | [09_client_workspace.md](09_client_workspace.md)、[03_shared.md](03_shared.md) のうち対象の文書。トップレベルの依存が変わらなければ `01` は更新しない |
| サーバの `lib` 直下モジュール群・Application の子プロセス・HTTP ルート | 対象サービス: [auth](04_auth_server.md)・[assets](05_assets_server.md)・[world](06_world_server.md)・[relay-agent](08_relay.md) |
| Relay の zenohd 設定（ACL・リスナーなど）や WebTransport Gateway | [08_relay.md](08_relay.md)・[relay-server.md](../relay-server.md)・[wt-gateway.md](../wt-gateway.md) |
| `.proto`・`protocol/src` の公開モジュール・Port 用バイナリ | [07_protocol.md](07_protocol.md)。`PROTOCOL_PIN` 文字列の正本は `protocol/src/lib.rs`（他文書は参照） |
| プロセス間の接続先・方向・通信手段 | [02_runtime_flows.md](02_runtime_flows.md)。既存接続上のルートやメッセージだけが変わる場合は、該当のサービス文書・ワイヤ契約・経路詳細を更新する |
| 機能横断の具体的な処理順序・データの流れ | 経路別の詳細文書（例: [音声通話・当事者通報](flows/voice-safety.md)） |
| 脅威・防御責任・非保証 | [信頼境界](../trust-boundary.md)。特に Zenoh キー族・HTTP 門番・IPC の新設や変更は、該当行の更新をスライスの完了条件に含める |
| コンポーネントの保証・非保証 | 対応する保証表（例: [client.md](../client.md)・[wt-gateway.md](../wt-gateway.md)）。実装済みの範囲と、なお未保証の UX・運用水準を分け、変更した経路の非保証を同じ PR で直す |

`current/` の地図は「何がどこに繋がっているか」を持つ。信頼境界と保証表は `architecture/` 側の正本を参照。
