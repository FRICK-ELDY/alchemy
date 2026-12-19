---
id: s-810
title: デフォルトルームに Light エンティティを配置し、回転でライト角度を制御する (Wave 2)
track: world-editing
status: done
issue: https://github.com/FRICK-ELDY/alchemy/issues/810
depends_on:
  - s-808
---

# s-810: デフォルトルームに Light エンティティを配置し、回転でライト角度を制御する (Wave 2)

## 概要

デフォルトルーム整理 Wave 2 として、`World.DemoScene`（Elixir SSoT）および `alchemy_shared_sim::demo`（Rust ミラー）に Directional `Light` コンポーネントを持つエンティティ（`entity_id = 20`）を追加する。

- `entity_id = 20`: `blake3 = ""`, `half_extent = 0.0`, `flags = 0`, 初期回転 `q` は `q * Vec3::Y == normalize(0.45, 0.85, 0.35)`（従来の `WorldLightsUniform::default().dir_direction` と一致）。
- `components`: `component_id = 2001`, `owner_entity_id = 20`, `kind = Light (2)`, `LIGHT_KIND = 1 (Directional)`, `LIGHT_COLOR_RGBA = [1.0, 0.98, 0.94, 1.15]`。
- クライアントの `FrameLightsPacker::pack_from_frame_with_overrides` は既に `world_rot * Vec3::Y` で Directional ライト方向を算出しているため、Inspector からエンティティ `20` の回転（`ROT_QUAT`）や `Light` フィールド（Kind / Color / Range / Spot Angles）を編集するだけでリアルタイムにライト角度・色・種別を制御できる。

## 保証・非保証

- **保証**:
  - 新規作成ルームのデフォルトシーンに `entity_id = 20` の Light エンティティと `Light` コンポーネントが含まれること。
  - 初期回転・初期色が従来の `WorldLightsUniform::default()` と一致すること。
  - エンティティ `20` の回転変更が `FrameLightsPacker` の `dir_direction` に追従すること。
  - `World.DemoScene` と `alchemy_shared_sim::demo` の `entries` が共有 ManifestSeal ベクタ（`World.DemoSceneVector` / `alchemy_protocol::demo_scene_vector`）でビット一致すること。
- **非保証**:
  - 既存 DB に永続化済みルームのマイグレーション。
  - `LIGHT_KIND` を `Directional` 以外へ変更・無効化・削除した際の Directional ライト消灯（`FrameLightsPacker::new_default()` 由来のフォールバック太陽光が適用される）。
  - シャドウマップ（CSM）やライトギズモ描画。
