---
id: s-1118
slug: multi-relay-selection-and-agent-qos
status: planned
area: [world, relay, ci]
---

# s-1118 — マルチリレー選択・死活フェイルオーバーと `relay-agent` 収容上限 QoS 基盤

> 対応 Issue: [#1118](https://github.com/FRICK-ELDY/alchemy/issues/1118)  
> 親計画: [federation-and-relay-rollout-plan.md](../../memo/federation-and-relay-rollout-plan.md) · 参照: [08_relay.md](../../../0_doc/architecture/current/08_relay.md) · [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md)

**届ける結果（体感 1 文）:** 運営者が複数リレー拠点を登録でき、1 台が停止または収容上限に達しても `world-server` が健全な別リレーへ自動フェイルオーバーして入室・配線を継続できる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server` に複数リレー拠点（`relay_id`・`allocate_url`・`connect_url`・`enabled`・`weight`）の手動設定とバックグラウンド死活監視（`/health`＋応答遅延・失敗時バックオフ）を追加し、Allocation Token 発行時に健全リレーを選出する | 公網上の第三者リレー自動発見（`/.well-known/alchemy-relay-info.json`）や、70:30 等の商用課金分配（`market-server` 範囲） |
| 既存の `AllocationToken` `relay_id` 署名（`world/allocation_token.ex`）と `relay-agent` 側 `relay_id` 不一致拒否（`agent_state.rs`）を前提に、`room_token_issuer.ex` の `:default_relay_id` 固定をマルチリレー選出結果へ差し替え、異リレー間のトークン流用拒否を複数リレー構成の結合テストで固定する | 単一ルームのトラフィックを複数リレー間でリアルタイム中継するマルチリレー Zenoh ブリッジ |
| `relay-agent` に既存の `sub × IP` 帯域制限（`throughput.rs`）に加えて拠点全体の同時アクティブ割当上限（ソフト／ハード CCU 上限）と過負荷 `429` + `Retry-After` 応答・Prometheus メトリクス（既存 `alchemy_relay_*` プレフィックス統一）を追加する | `relay-server` 本体の L7 プロキシ化や新規外部クレート追加（`relay-agent/` は `Apache-2.0` を維持） |

## 完了条件

1. `world-server` に複数リレー設定ローダ（既存の単一リレー環境変数とも後方互換）と死活監視 GenServer（責務分離、`/health` チェック、ダウン・過負荷リレーの自動退避と復帰）を実装する。
2. `room_token_issuer.ex` の `:default_relay_id` 固定を死活監視で選出した対象リレーの `relay_id`（および対応 `allocate_url` / `connect_url`）へ差し替え、既存 `allocation_token.ex` / `relay-agent/src/agent_state.rs` の `relay_id` 拘束により別リレーへのトークン流用が fail-closed 拒否されることを複数リレー結合テストで固定する。
3. `relay-agent` に同時アクティブ割当数のソフト上限（メトリクス・警告）／ハード上限（`429` 拒否）と既存 `alchemy_relay_*` 規約に沿った `alchemy_relay_active_allocations`・`alchemy_relay_rejected_capacity_total` メトリクスを実装し、割当解放／期限切れでカウントがリークしないことを検証する。
4. `world-server` が 1 系リレーのダウンまたは `429` 過負荷応答を受けた際に別リレーへフェイルオーバーして入室可能であること、全リレー不可時は fail-closed（`503`）で落ちないことをテストで証明する。
5. `world-server` の `mix test`・`mix format`、`relay-agent` の `cargo test`・`cargo clippy --all-targets -- -D warnings` が緑であり、[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) と [08_relay.md](../../../0_doc/architecture/current/08_relay.md) を同期する。

## 主変更境界

- `world-server/lib/world/relay/`（複数リレー設定・死活監視 GenServer・選択ロジック）
- `world-server/lib/world_web/controllers/room_token_issuer.ex`（`relay_id` クレーム・フェイルオーバー）
- `relay-agent/src/`（`relay_id` 検証・CCU 収容上限・`429` 応答・Prometheus メトリクス）
- `.workspace/0_doc/architecture/current/{06_world_server.md,08_relay.md}`

← [親計画](../../memo/federation-and-relay-rollout-plan.md) · [目次](../../README.md)
