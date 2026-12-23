---
id: s-1042
slug: texture2d-asset-and-gpu-cache
status: planned
area: [protocol, shared-sim, client, host, docs]
surface: [desktop, vr]
---

# s-1042 — `Texture2D` コンポーネントと `AssetDecodeBudget` 保護 GPU テクスチャキャッシュ

> 対応 Issue: [#1042](https://github.com/FRICK-ELDY/alchemy/issues/1042)

**届ける結果（体感 1 文）:** `alch://` 資産 URI・色空間（sRGB / Linear）・フィルタ／ラップ設定を持つ `Texture2D` コンポーネントを `ComponentRole::Texture` として配置でき、`AssetDecodeBudget` 保護下の GPU テクスチャキャッシュで安全に読み込める。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `ComponentRole::Texture`（`= 12`）と `ComponentKind::Texture2D = 38`（帯域 `3800..=3899`: `TEXTURE_2D_ASSET_URI` / `TEXTURE_2D_COLOR_SPACE` / `TEXTURE_2D_WRAP_MODE` / `TEXTURE_2D_FILTER_MODE`）を `Assets / Textures` カテゴリに登録する | テクスチャのインゲームペイント・圧縮テクスチャ（BC7 / KTX2）トランスコード・ミップマップ生成ツール |
| `alch://` URI 検証（`parse_asset_uri`）・`scene_contains_blob_blake3` 互換検査（所有権ロンダリング防止）を `StaticMesh`（`s-814`）と同じ fail-closed 契約で適用する | `LilToonMaterial` への各スロット結線（[s-1044](s-1044-liltoon-texture-slots.md)） |
| クライアントに `(blake3, color_space)` キーの GPU テクスチャキャッシュ（`client/app/src/material/texture_cache.rs`）を実装し、`AssetDecodeBudget`（解像度・総ピクセル数・バイト上限）を超過した画像や破損バイト列を fail-closed で拒否し、1×1 白（sRGB / Linear）・1×1 平坦法線（`[128, 128, 255, 255]`）デフォルトテクスチャへフォールバックする | 未検証外部 HTTP URL からの直接テクスチャフェッチ |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`protocol/src/edit_field/{known.rs,band_checks.rs}` に `TEXTURE_2D_*`（`3800..=3803`）が登録され、URI・Enum の fail-closed 検証テストが緑
- [ ] `client/shared-sim/src/scene_store/components/` に `ComponentRole::Texture`・`Texture2DAssetView`・`ComponentKind::Texture2D = 38` が登録され、`texture_2d_asset_view` と `scene_contains_blob_blake3`（`Texture2D` URI 含む）のテストが緑
- [ ] `client/app/src/material/texture_cache.rs` に `AssetDecodeBudget` 保護付きデコード・LRU/上限管理・キャッシュヒット再利用・破損データ時のデフォルトフォールバック（白・平坦法線）が実装され、単体テストが緑
- [ ] `client/host-server/src/edit/` で `Texture2D` の Attach / SetField / `RoomSnapshot` 往復テストが緑
- [ ] `architecture/current/07_protocol.md`・`10_client_app.md`・`12_shared_sim.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/{known.rs,band_checks.rs,tests.rs}`
- `client/shared-sim/src/scene_store/components/{roles.rs,catalog.rs,assets/textures/}`
- `client/shared-sim/src/scene_store/projection/asset_views.rs`
- `client/app/src/material/texture_cache.rs`
- `client/host-server/src/edit/`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1044](s-1044-liltoon-texture-slots.md) · [s-1049](s-1049-shader-ir-wgsl-codegen-and-async-pso.md)
