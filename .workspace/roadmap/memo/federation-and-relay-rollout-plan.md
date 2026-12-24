# 連合（Federation）・Verifier 波及フック・マルチリレー展開計画（s-1115〜s-1118）

**位置づけ:** [federation-plan.md](federation-plan.md) および [federation-lab-plan.md](federation-lab-plan.md) を親計画とし、単一運営（Federation OFF・単一リレー）から 2 拠点の安全な最小連合・Verifier 境界統一・マルチリレー基盤へ段階展開するための 4 本の縦スライス計画。  
**前提:** 運営識別・接続前確認（`s-963`〜`s-966`、`s-1101`）、2 拠点 Federation OFF Docker ラボ（[s-1070](../slices/federation/s-1070-federation-docker-lab.md)）、`alch://<authority>/blob/<64-hex>` パーサ（`protocol` / `world-server`）、`World.Verifier.RippleEngine` Behaviour と `:save` 本番配線が `main` に存在する。

## 1. 背景と現状のギャップ

| 領域 | 現状（現行コード） | 足りないリンク |
|:---|:---|:---|
| 案内の連合（B→A） | `s-1070` で 2 拠点分離ラボが稼働済み。`client/app` の連合画面はスタブ（`worlds/federation.rs`） | `world-server` の明示連合台帳・B 側展示エクスポート・A 側 60 秒ポーリング独立キャッシュ・片側即時停止・MainHub 外部案内＆訪問予行確認カード |
| 外部 `alch://` 取得 | `protocol::asset_uri` と `world-server` は外部 authority を受理するが、`client/app` `assets_fetch/` は自 `assets_url` 一致のみ許可 | 運営承認済み外部 authority 許可リストに基づく安全フェッチ（自拠点 Bearer 非送出・SSRF 遮断・`blake3` 照合）と `assets-server` 最小所有権境界 |
| Verifier 波及フック | `World.Verifier.RippleEngine` は `:save | :room_snapshot | :ownership | :grant` を定義するが、本番配線は `:save` のみ | `:room_snapshot` / `:ownership` / `:grant` の HTTP・ドメイン境界への `verify_ripple/3` 配線と OSS 既定 ACL の統一 |
| マルチリレー・QoS | `world-server` は単一リレー固定。`relay-agent` は `sub × IP` 帯域制限のみで CCU 収容上限・過負荷退避なし | 複数リレーの手動登録・死活監視フェイルオーバー・`relay_id` 拘束 Allocation Token と `relay-agent` 同時割当上限 QoS / Prometheus メトリクス |

## 2. スライス一覧と依存関係

| 順 | スライス | 主担当領域 | 依存 | 役割 |
|:---|:---|:---|:---|:---|
| 1 | [s-1115](../slices/federation/s-1115-exhibit-federation-b-to-a-catalog.md) | `federation` | `s-1070`, `s-966`, `s-1101` | 案内の連合（B→A 展示カタログ交換・明示許可台帳・片側即時停止・訪問予行カード） |
| 2 | [s-1116](../slices/federation/s-1116-federated-alch-uri-allowlist-fetch.md) | `federation` | `s-1115` | 許可台帳ベース外部 `alch://<authority>/blob/<64-hex>` の安全フェッチと所有権境界 |
| 3 | [s-1117](../slices/world-editing/s-1117-world-verifier-remaining-ripple-hooks.md) | `world-editing` | — | `World.Verifier.verify_ripple/3` の残フック配線（`:room_snapshot` / `:ownership` / `:grant`） |
| 4 | [s-1118](../slices/federation/s-1118-multi-relay-selection-and-agent-qos.md) | `federation` | — | マルチリレー選択・死活フェイルオーバーと `relay-agent` 収容上限 QoS 基盤 |

`s-1117` と `s-1118` は `s-1115` と独立して並列着手可能。`s-1116` は `s-1115` の連合台帳（承認済み相手運営・権威配布経路）を前提とする。進捗の正本は各スライス文書の `status` とする。

## 3. 親計画（federation-plan.md）との厳格整合

- **段階を飛び越えない**: [federation-plan.md](federation-plan.md) §5 に従い、まず `s-1115` で「案内の連合（B→A 単方向）＋訪問の予行（接続切替）」を成立させる。身元を引き継ぐ訪問（P2+ OIDC / 外部 JWT 受入れ、[federation-identity-plan.md](federation-identity-plan.md)）は別段のセキュリティレビューと運用実績の後とする。
- **トークンと秘密の越境禁止**: どのスライスでも自拠点の User Bearer JWT・Refresh Token・パスワード・部屋鍵・既存 `/internal/*` シークレットを外部運営へ送らない。外部 `alch://` 取得（`s-1116`）でも外部ホスト向けリクエストから `Authorization` を構造上除外する。
- **片側即時停止と巻き添えゼロ**: 連合機能は既定 OFF とし、相手拠点が応答不能・改ざん応答・停止しても自拠点の通常カタログ・入室・保存を一切ブロックしない。
- **ライセンス境界（`license-and-boundaries.mdc`）**:
  - `s-1117` の `DefaultRippleEngine` は OSS 責務の権限・不変条件のみ実装する（Proprietary 統計閾値・Frame Spot-Check は一切混入しない）。
  - `s-1118` の `relay-agent/` は Tier ①（`Apache-2.0`）、`world-server/`・`assets-server/`・`client/` は Tier ②（`MPL-2.0`）を維持する。新規外部依存の無断追加はしない。

## 4. 参照

- [連合計画（親計画）](federation-plan.md)
- [2 拠点連合ラボ計画](federation-lab-plan.md) · [s-1070](../slices/federation/s-1070-federation-docker-lab.md)
- [身元を引き継ぐ訪問計画（P2+ 候補）](federation-identity-plan.md)
- [現行コード地図: assets-server](../../0_doc/architecture/current/05_assets_server.md) · [world-server](../../0_doc/architecture/current/06_world_server.md) · [relay](../../0_doc/architecture/current/08_relay.md)
- [信頼境界](../../0_doc/architecture/trust-boundary.md) · [Assets 脅威モデル](../../0_doc/architecture/assets-threat-model.md)
