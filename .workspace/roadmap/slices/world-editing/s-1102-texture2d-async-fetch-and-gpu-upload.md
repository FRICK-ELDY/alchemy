---
id: s-1102
slug: texture2d-async-fetch-and-gpu-upload
status: done
area: [world, host, shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-814, s-1042, s-1044, s-1049]
---

# s-1102 — `Texture2D` 非同期フェッチ・`GpuTextureCache` 自動アップロード結線と World `PlaceHashes`/Save 検疫・Ticket 統合

> 対応 Issue: [#1102](https://github.com/FRICK-ELDY/alchemy/issues/1102)

**届ける結果（体感 1 文）:** 部屋内の `Texture2D` コンポーネントに `alch://` 資産 URI（既存または SpawnTicket で新規導入した PNG 等）を設定すると、バックグラウンドで安全に取得・検証されたテクスチャが自動的に GPU へアップロードされ、`LilToonMaterial` 7 スロットと Dual-AST シェーダー 8 スロットにリアルタイム反映され、Room Save 後も全参加者へ `PlaceRead` 配信できる。

根拠: [asset-save-vcs-pipeline-plan.md](../../memo/asset-save-vcs-pipeline-plan.md)（Slice 2）· [s-814](s-814-static-mesh-and-asset-uri.md) · [s-1042](s-1042-texture2d-asset-and-gpu-cache.md) · [s-1044](s-1044-liltoon-texture-slots.md) · [s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world-server` の `World.AssetUri`・`World.PlaceHashes.from_scene/1`・`World.Rooms.Scene.{Save,SavePatches.Normalize}` を `StaticMesh`（`kind = 19`, `prop_key = 1900`）に加えて **`Texture2D`（`kind = 38`, `prop_key = 3800`）** へ拡張し、Save 時の `alch://` 構文正規化・所有権ロンダリング防止検疫・`PlaceRead` 許可ハッシュ収集を fail-closed で適用する | 未知の外部フェデレーション authority からの直接 HTTP 取得（`alch://<unknown-host>/blob/...` はネットワーク通信せず fail-closed） |
| **独立 `Texture2D` blob の新規導入 `SpawnTicket` 経路**: 3D メッシュの `SceneEntry.blake3` に載らない独立 PNG 等の `Texture2D` blob を新規導入・Save できるよう、`host-server`（既実装の `s-1042` `TEXTURE_2D_ASSET_URI` 正規化・`scene_contains_blob_blake3`／`prefab_ticket` 出所検疫を維持したうえで、未 Save の検証済み資産チケットを `pending_asset_tickets` に保持し Save パッチの `asset_tickets` へ載せる）と `world-server`（`room_scene_controller.ex` ホワイトリスト＋`World.Rooms.Scene.Save` で `asset_tickets` を既存 `World.SpawnTicket` 検証し、通過ハッシュのみ `allowed_room_blake3s` に合流させる）を結線する | `Texture2D` の `WrapMode (3802)` / `FilterMode (3803)` に応じた GPU サンプラー動的切替（現行 `ToonBindGroupCache` / `DualAstPipeline` は単一サンプラーを維持） |
| `client/shared-sim/src/scene_store/projection/texture_views.rs` にライブ `Texture2D` の解決要求収集ヘルパ（`collect_resolved_texture_2d_requests`：`(blake3, color_space, asset_uri)` の決定論的抽出）を追加し、`client/app` の generation-gated 非同期フェッチワーカー（GLB `ClearMeshes` 非干渉の独立 `fetch_generation` 照合・同一キー重複フェッチ抑止・失敗キャッシュによるリトライ暴走防止・Leave／接続先切替時クリア）へ結線する | BC7 / KTX2 トランスコード、ミップマップ自動生成、ディスク永続テクスチャキャッシュ、Web Guest（Wasm）側への `GpuTextureCache` 移植 |
| `client/app/src/api/assets_fetch/` で `Texture2D` 向け取得（`asset_uri_authority_allowed` による自 `assets_url` ホスト限定・`PlaceRead` 付与・入力バイト上限・`blake3` 照合・バックグラウンドでの `decode_texture2d_rgba` による `AssetDecodeBudget` 検証）を実行し、メイン描画スレッドの `SceneGpu` フレーム先頭で `GpuTextureCache::insert_decoded_rgba`（デコード済み `DecodedTextureRgba` を再デコードなしで直接アップロードする新設メソッド）へ投入する（`texture_cache/{gpu.rs,decode.rs,index.rs}` の未結線 `#[allow(dead_code)]` を撤去） | ダウンロード途中の協調キャンセル（HTTP タイムアウト境界で遮断）、インゲームテクスチャペイント |
| アップロード完了による `GpuTextureCache::generation()` 進行を `ToonBindGroupCache`（`LilToonMaterial` 7 スロット）と `DualAstPipeline`（Dual-AST 8 スロット）が検知して BindGroup を更新し、未ロード・破損・予算超過・外部 authority 拒否時は既存の 1×1 デフォルト（`WhiteSrgb` / `WhiteLinear` / `FlatNormal`）へ安全フォールバックする（VR 90〜120Hz 描画ループをブロックしない） | — |

## 完了条件

- [x] `world-server/lib/world/{asset_uri.ex,place_hashes.ex}`・`world-server/lib/world_web/controllers/room_scene_controller.ex`・`world-server/lib/world/rooms/scene/{save.ex,save_patches/normalize.ex}` が `Texture2D`（`kind = 38`, `prop_key = 3800`）の URI 正規化・`PlaceHashes` 収集・`asset_tickets` 検証・Save 所有権ロンダリング拒否に対応し、Elixir テスト（既存 `blake3` 受理・有効 `asset_tickets` 受理・偽造／期限切れ／無チケット `blake3` 拒否）が緑
- [x] `client/host-server/src/edit/{prefab.rs,save.rs}`・`live_edit/` が既存の `s-1042` `TEXTURE_2D_ASSET_URI` 検疫を保持しつつ、独立 `Texture2D` の `prefab_ticket` 検証済み `blake3` を `pending_asset_tickets` に記録して Save 時の `asset_tickets` へ送信し、Save 成功後にクリアする結合テストが緑
- [x] `client/shared-sim/src/scene_store/projection/texture_views.rs`（500 行近傍の `asset_views.rs` へ追記しない）に `Texture2D` 解決要求抽出ヘルパが追加され、無効化・デタッチ・削除済み・不正 URI を除外する単体テストが緑
- [x] `client/app/src/material/texture_cache/gpu.rs` にデコード済み `DecodedTextureRgba` をそのまま GPU へアップロードする受け口が追加され、非同期フェッチ → `decode_texture2d_rgba` → `SceneGpu` `GpuTextureCache` 結線が完了し、`texture_cache/{gpu.rs,decode.rs,index.rs}` の未結線 `#[allow(dead_code)]` が解消されている
- [x] 自動テストで以下を固定：
  - 未知外部 authority の `Texture2D` URI で HTTP 送信が発生しない（fail-closed）
  - `blake3` 不一致・`AssetDecodeBudget` 超過・破損 PNG がキャッシュへ入らず 1×1 デフォルトフォールバックを維持
  - `fetch_generation` 切替後（Leave / 再 Join）の遅着デコード結果が破棄される（GLB 専用 `ClearMeshes` では破棄されない）
  - アップロード後の `GpuTextureCache::generation()` 更新で `ToonBindGroupCache` / `DualAstPipeline` が新テクスチャへ切り替わる
- [x] `architecture/world-server.md`・`architecture/client.md`・`architecture/trust-boundary.md`・`architecture/current/{06_world_server,10_client_app,11_host_server,12_shared_sim}.md` をコードと同一 PR で更新する
- [x] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`mix format` / `mix test` / `cargo fmt` / `clippy --all-targets -D warnings` / 全関連テストが通る

## 主変更境界

- `world-server/lib/world/{asset_uri.ex,place_hashes.ex}` · `world-server/lib/world_web/controllers/room_scene_controller.ex` · `world-server/lib/world/rooms/scene/{save.ex,save_patches/normalize.ex}`
- `client/host-server/src/edit/{prefab.rs,save.rs}` · `client/host-server/src/live_edit/` · `client/host-server/src/room_token/room_scene/save.rs`
- `client/shared-sim/src/scene_store/projection/texture_views.rs`
- `client/app/src/api/assets_fetch/` · `client/app/src/room/` · `client/app/src/scene/shared_state/` · `client/app/src/scene/gpu/{frame_sync.rs,toon_bind_group_cache.rs,dual_ast_pipeline.rs}` · `client/app/src/material/texture_cache/{gpu.rs,decode.rs,index.rs}`
- [`world-server.md`](../../../0_doc/architecture/world-server.md) · [`client.md`](../../../0_doc/architecture/client.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) · [`06_world_server.md`](../../../0_doc/architecture/current/06_world_server.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/asset-save-vcs-pipeline-plan.md) · 前: [s-1042](s-1042-texture2d-asset-and-gpu-cache.md) · [s-1044](s-1044-liltoon-texture-slots.md) · 次: [s-1104](s-1104-room-save-component-and-node-persistence.md)
