---
id: s-1117
slug: world-verifier-remaining-ripple-hooks
status: planned
area: [world]
---

# s-1117 — `World.Verifier.verify_ripple/3` の残フック配線（`:room_snapshot` / `:ownership` / `:grant`）

> 対応 Issue: [#1117](https://github.com/FRICK-ELDY/alchemy/issues/1117)  
> 親計画: [federation-and-relay-rollout-plan.md](../../memo/federation-and-relay-rollout-plan.md) · 参照: [06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) · [x0112](../x0112-verifier-ripple-b-plan.md)

**届ける結果（体感 1 文）:** Save だけでなく、スナップショット反映・所有権／編集権限変更・ルーム外権限付与（Grant）のすべての波及境界が `World.Verifier.verify_ripple/3` を一貫して通り、OSS 既定 ACL と将来の拡張エンジン注入が単一契約で機能する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server` の `:ownership`（部屋所有権・`eligible_hosts` / `editor_subs` / `visibility` / `content_rating` 変更・`takeover` 等の権限移譲系）、`:grant`（`place_read`・Room Token / Allocation 発行など権限付与境界）、`:room_snapshot`（canonical scene / manifest seal 更新境界）へ `World.Verifier.verify_ripple/3` を配線する | ライブ Frame / XPBD 計算正当性の抜き打ち検疫（Frame Spot-Check は B 案で追わない） |
| `DefaultRippleEngine` には OSS 責務の権限・不変条件（`actor_sub` 必須・owner 権限・未許可エスカレーション拒否等）のみを fail-closed 実装し、`{:reject, reason}` は 422、`{:error, reason}` は 500 として既存 `:save` のエラー契約と統一する | Proprietary な統計閾値・異常スコア・学習済みモデルの OSS ツリー混入（`license-and-boundaries.mdc` 厳守） |
| `:world, :ripple_engine` 設定でカスタム `RippleEngine` を差し替えた際、`:save` / `:room_snapshot` / `:ownership` / `:grant` の 4 種すべてが構造化コンテキスト（`actor_sub`・`owner_sub`・対象差分・必要に応じ `op_chain_hash`）を受け取り、拒否時に DB 永続化やトークン発行を一切コミットしない | 既存の JWT 検証・ManifestSeal 検証・schema 検証の置換や緩和（既存門番はすべて維持し、波及フックを直列適用） |

## 完了条件

1. `world-server` の以下 3 種の波及操作パスへ `World.Verifier.verify_ripple(room_id, kind, context)` を配線する（永続化・トークン発行の直前で検証し、非 `:ok` 時は副作用を発生させない）:
   - `:room_snapshot`: canonical scene / manifest seal 更新を伴うスナップショット反映経路。
   - `:ownership`: 部屋設定・権限移譲（`owner` / `eligible_hosts` / `editor_subs` / `visibility` / `content_rating` / `takeover` 等）。
   - `:grant`: `place_read` および Room Token / Allocation 発行境界。
2. `World.Verifier.DefaultRippleEngine` に 3 種それぞれの OSS 既定不変条件（欠落 `actor_sub` の fail-closed 拒否、非 owner による owner 専用操作の `{:reject, _}` 等）を明文化・実装し、既存 `:save` の `canonical_despawn_forbidden` 契約を壊さない。
3. コントローラ層のエラー変換を既存 `:save` と統一し、`{:reject, reason}` → `422`、`{:error, reason}` → `500` を返し、内部秘密や生スタックトレースをレスポンスへ漏らさない。
4. `world-server/test/` にテスト用カスタム `RippleEngine` を注入した検証を追加し、4 種（`:save` / `:room_snapshot` / `:ownership` / `:grant`）すべてについて `:ok`・`{:reject, :policy}`（422＋DB/トークン非発行）・`{:error, :backend_down}`（500＋DB/トークン非発行）を網羅検証する。
5. `mix test`・`mix format` が緑であり、[06_world_server.md](../../../0_doc/architecture/current/06_world_server.md) の `verify_ripple/3` 未配線メモを更新する。

## 主変更境界

- `world-server/lib/world/verifier/{ripple_engine.ex,default_ripple_engine.ex}`・`world-server/lib/world/verifier.ex`
- `world-server/lib/world/` および `world-server/lib/world_web/controllers/{room_controller.ex,room_scene_controller.ex,room_host_controller.ex,room_place_controller.ex,room_token_issuer.ex}`
- `world-server/test/world/`・`world-server/test/world_web/controllers/`
- `.workspace/0_doc/architecture/current/06_world_server.md`

← [親計画](../../memo/federation-and-relay-rollout-plan.md) · [目次](../../README.md)
