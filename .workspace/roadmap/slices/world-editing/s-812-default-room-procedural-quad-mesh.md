---
id: s-812
title: 地面クワッドを廃止し、プロシージャル QuadMesh コンポーネントとデフォルトルーム地面エンティティを導入 (Wave 3)
track: world-editing
status: done
issue: https://github.com/FRICK-ELDY/alchemy/issues/812
depends_on:
  - s-810
---

# s-812: 地面クワッドを廃止し、プロシージャル QuadMesh コンポーネントとデフォルトルーム地面エンティティを導入 (Wave 3)

## 概要

デフォルトルーム整理 Wave 3 として、`SceneGpu` のハードコード床メッシュを廃止し、プロシージャル `QuadMesh` コンポーネントおよびデフォルトルームの地面エンティティ（`entity_id = 21`）へ移行する。

- **プロトコル (`protocol`)**: `ComponentKind::QuadMesh = 18` 帯（`1800..=1899`）に `QUAD_MESH_WIDTH = 1800`・`QUAD_MESH_DEPTH = 1801`（`f32` LE・有限正）を登録し、`is_procedural_quad_field_id` 経由で `known_field_id` に組み込む。
- **コンポーネント (`client/shared-sim`)**: `QuadMesh`（`ComponentKind::QuadMesh = 18`, `ComponentRole::Mesh`, `category_path: &["Assets", "Procedural Meshes"]`）および `MeshAssetView::Quad { width, depth }` を追加。
- **デフォルトルーム (`World.DemoScene` / `alchemy_shared_sim::demo`)**: `entity_id = 21`（`DEMO_FLOOR_ENTITY_ID`、`r=0.22, g=0.24, b=0.28, a=1.0`）に `QuadMesh(40.0, 40.0)` + `Material` + `MeshRenderer` を付与。Inspector の Hierarchy / Entity Inspector から地面エンティティの Transform・Width・Depth・Material を直接編集できる。
- **クライアント描画 (`client/app`)**: `SceneGpu` のハードコード床（`floor_offset` / `floor_vertex_buffer`）を廃止し、単位 XZ クワッド（`[-0.5, +0.5]`, `y = 0`, 法線 `+Y`）を用いた `PrimitiveMeshSlot::Quad` / `ProceduralDrawShape::Quad { width, depth }` 描画へ統一。

## 保証・非保証

- **保証**:
  - `QuadMesh` の `Width` / `Depth` は有限かつ正の値のみ受理（fail-closed）。
  - デフォルトルームの地面（`entity_id = 21`）がプロシージャル `QuadMesh` 経由で従来と同一の 40m × 40m・色 `[0.22, 0.24, 0.28, 1.0]` で描画され、Inspector に表示・編集できること。
  - `entity_id = 21` は描画専用ノード（Collider・`ObjectRoot` なし）として `host-server` のアイドル時 `has_pending_procedural_box_empties` を `false` に保つこと。
  - `World.DemoScene` と `alchemy_shared_sim::demo` の `entries` が共有 ManifestSeal ベクタでビット一致すること。
- **非保証**:
  - 既存 DB に永続化済みルームへの地面エンティティ自動マイグレーション。
  - 両面描画（double-sided）や物理の解析的地面（`y = 0`）自体の動的変形。
