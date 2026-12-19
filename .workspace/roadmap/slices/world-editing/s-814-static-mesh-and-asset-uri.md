---
id: s-814
title: StaticMesh コンポーネントとフェデレーション対応 Asset URI (alch://) 基盤を導入 (Wave 4)
track: world-editing
status: done
issue: https://github.com/FRICK-ELDY/alchemy/issues/814
depends_on:
  - s-812
---

# s-814: StaticMesh コンポーネントとフェデレーション対応 Asset URI (`alch://`) 基盤を導入 (Wave 4)

## 概要

デフォルトルーム整理 Wave 4 として、今後の静的アセット全般（`StaticMesh` / 将来の `StaticTexture2D` / `StaticAudioClip` 等）の共通基盤となるフェデレーション対応 Asset URI（`alch://`）正本仕様と、`StaticMesh` コンポーネント・所有権ロンダリング防止門番・クライアント非同期解決および描画・Inspector 編集を導入する。

- **プロトコル (`protocol`)**:
  - `protocol/src/asset_uri.rs` に統一 Asset URI パーサ・正規化・fail-closed 検証（`MAX_ASSET_URI_BYTES = 256`、`alch:///blob/<64-hex>` / `alch://<authority>/blob/<64-hex>`・空文字許可・`localhost` / 私的ドメイン / IP リテラル / ポート / query / fragment 禁止）を新設し、Rust / Elixir 共有ベクタ `protocol/testdata/asset_uri_vectors.json` を追加する。
  - `ComponentKind::StaticMesh = 19` 帯（`1900..=1999`）に `STATIC_MESH_ASSET_URI = 1900` を登録し、`is_static_mesh_field_id` 経由で `known_field_id` に組み込む。
- **コンポーネント・共有モデル (`client/shared-sim`)**:
  - `StaticMesh`（`ComponentKind::StaticMesh = 19`, `ComponentRole::Mesh`, `category_path: &["Assets", "Static Meshes"]`, `FieldValueKind::AssetUri`）を追加。
  - ゼロアロケーション `Copy` を維持したまま `MeshAssetView::Static { blake3: [u8; 32] }` を追加し、`SceneStore` 内の既知 `blake3` 集合・ライブ `StaticMesh` 解決要求を抽出する純関数を提供する。
- **World Server (`world-server`)**:
  - `World.AssetUri`（`protocol/testdata/asset_uri_vectors.json` でクロス言語一致検証）を新設。
  - `World.PlaceHashes.from_scene/1` が `entries[].blake3` に加えて `components[]` 内の `StaticMesh` の `blake3` も ManifestSeal 時に収集する。
  - Save 門番（`World.Rooms.Scene.Save` / `SavePatches`）で `components` 内の `StaticMesh` URI の構文検証および `components` / `fields` パッチ双方での未承認・無チケットの未知 `blake3` 混入を fail-closed 拒否する。
- **Host Server (`client/host-server`)**:
  - `SetField` / `Batch` / `SpawnPrefab` 検疫で `STATIC_MESH_ASSET_URI` の構文検証・小文字正規化（`SceneStore` と配信 `EditCommit` を一致）を行い、非空 `blake3` は現在その部屋の `SceneStore` に既出の `blake3` または `prefab_ticket` 検証済みハッシュのみ受理する（legacy `SetField(BLAKE3)` にも同一の出所検疫を適用し、同一バッチ経由を含む所有権ロンダリングを防止）。
- **クライアント (`client/app`)**:
  - 外部 authority の fail-closed 判定（authority 省略または接続中 `assets_url` のホスト名一致のみ GET 許可、未知外部 authority はネットワーク通信せずプレースホルダ）。
  - `SceneStore` 同期時（Manifest / RoomSnapshot / ライブ EditCommit）に新規 `StaticMesh` 解決要求を `mesh-remount` ワーカーへ非同期投入する。
  - `StaticMesh` + `MeshRenderer` + `Material` の描画パスを追加（エンティティ Transform そのまま・コイン専用 tilt / 自動スケールなし・GLB `baseColorTexture` + `Material` PBS/Toon 適用）。
  - Inspector（`spatial_lens/`）で `FieldValueKind::AssetUri` のインライン表示・編集に対応する。

## 保証・非保証

- **保証**:
  - `alch://` URI は Rust (`alchemy-protocol`) と Elixir (`World.AssetUri`) で共有テストベクタに完全一致し、不正構文・私的ドメイン・IP リテラル・ポート指定を fail-closed で拒否する。
  - ライブ `SetField` および `Save` 経由で、部屋に未承認の他人プライベート blob の `blake3` を `StaticMesh` に混入させて `PlaceRead` で読み出す所有権ロンダリングを拒否する。
  - 未知の外部 authority を持つ `StaticMesh` に対してクライアントが自動 HTTP GET（IP 露出・Bearer トークン送信）を行わず、プレースホルダ表示へ fail-closed する。
  - 既存の `SceneEntry.blake3`（デフォルトルームのコイン・インベントリ）経路と破壊なく共存する。
- **非保証**:
  - 外部フェデレーションノードへの実際のクロスドメイン HTTP 取得・認証プロトコル。
  - `alch://.../vcs/<repo_id>@<rev>` のクライアント実行時解決。
  - デフォルトルームのコインの `StaticMesh` 移行（Wave 5 で実施）。
  - `StaticTexture2D` / `StaticAudioClip` 等の他アセット種別コンポーネント。
