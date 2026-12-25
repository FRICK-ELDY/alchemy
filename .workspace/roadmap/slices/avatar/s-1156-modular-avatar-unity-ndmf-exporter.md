---
id: s-1156
slug: modular-avatar-unity-ndmf-exporter
status: planned
area: [client-core, app, unity-tools, docs]
surface: [desktop, vr]
depends_on: [s-1149, s-1150, s-1152, s-1153]
---

# s-1156 — Modular Avatar / NDMF 対応 Unity Alchemy アバターエクスポーター（VRC アバター変換・第一目標）

> 対応 Issue: [#1156](https://github.com/FRICK-ELDY/alchemy/issues/1156)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [Modular Avatar Docs](https://modular-avatar.nadena.dev/ja/docs/intro) · [s-1053](../world-editing/s-1053-unity-liltoon-import-mapper.md) · [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md)

**届ける結果（体感 1 文）:** Modular Avatar（NDMF）で衣装・メニュー・PhysBone・lilToon を組んだ VRChat 用アバターを、Unity 上のワンクリック変換で Alchemy 用アバターファイルへ書き出し、Alchemy 画面へドラッグ＆ドロップしてそのままプレイできる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| Unity エディタ向けパッケージ `tools/unity-alchemy-exporter/`（`MPL-2.0`、NDMF ビルド後フック / 専用 Export ウィンドウ）を提供し、Modular Avatar（`MA Merge Armature` / `MA Mesh Settings` / `MA Mesh Cutter` / `MA Parameters` / `MA Menu Item` 等）および他 NDMF プラグイン（AAO 等）が処理完了した直後の統合アバターを対象に、単一 `.glb`（または `.vrm`）＋`ALCHEMY_avatar` glTF 拡張メタデータへ書き出す | Rust クライアント単体での `.unitypackage` 直接展開や NDMF / Modular Avatar C# コードの Rust 側直接実行 |
| 書き出しデータに ① Humanoid 55 ボーンマッピング・`eye_height` ② 統合済み SkinnedMesh・複数 Submesh・BlendShape ③ `lilToon` マテリアルプロパティ（既存 `s-1053` `client-core::liltoon_import` がそのまま読み込める JSON 契約）とテクスチャ ④ VRC PhysBone パラメータ → `avatar_rig` XPBD 互換チェイン定義 ⑤ MA Expression メニュー／表情トグル定義 を格納する | VRChat SDK / Modular Avatar / lilToon バイナリ本体の本リポジトリへの再配布同梱（ユーザー既存 Unity プロジェクトの依存として利用） |
| `client/client-core/src/avatar_import/` 側で `ALCHEMY_avatar` 拡張スキーマ（バージョン `1`）の決定論的デコード・診断レポート・`AssetDecodeBudget` 検疫を実装し、Unity 側エクスポーターと Rust 側デコーダを **単一テストベクタ JSON** で契約同期する | 全 VRChat サードパーティシェーダー（Poiyomi / UTS / カスタム HLSL）・VRC 固有の複雑な Animator ステートマシン／Contact／Constraint／AudioLink の 100% 完全再現 |
| 未対応機能（Fur / Refraction / Gem / AudioLink / 未対応カスタムシェーダー / 複雑 Constraint 等）は書き出し時に警告・診断一覧としてユーザーへ明示し、書き出し全体がクラッシュせず安全にフォールバックする | 有償・ライセンス制限アバターの著作権保護回避や再配布補助機能 |

---

## 設計境界・契約

- **なぜ Unity NDMF ビルド後フックを正道とするか**:
  - Modular Avatar は NDMF パイプライン実行時に初めて衣装ボーン統合・メッシュ最適化・メニュー合成が完了する。ビルド後スナップショットから書き出すことで、MA 自体のアップデートや周辺 NDMF ツール（AAO / FaceEmo 等）にも高い再現度で自動追従できる。
- **`ALCHEMY_avatar` glTF 拡張 JSON 契約（v1）**:
  - `schema_version: 1`
  - `humanoid`: 標準 55 ボーン名 → glTF ノードインデックス表 + `eye_height_m`
  - `liltoon_materials`: マテリアルインデックス → `s-1053` `liltoon_import` 互換プロパティマップ
  - `secondary_chains`: PhysBone 由来パラメータ（`root_node`, `anchor_kind`, `stiffness`, `damping`, `gravity`, `limit_angle` 等）→ `avatar_rig`（`s-1111`）へ安全クランプ変換
  - `expressions`: 表情・MA トグル定義（BlendShape バインド・Submesh 表示切替・排他フラグ）
- **セキュリティ・検疫**:
  - クライアント側は Unity エクスポーター出力であっても **無条件に信頼しない**。すべての数値・配列長・ノード参照・テクスチャサイズは [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) の `AssetDecodeBudget` で fail-closed 検疫する。

---

## 完了条件

- [ ] `ALCHEMY_avatar` v1 拡張スキーマ仕様書と共有テストベクタ JSON が整備され、`client/client-core/src/avatar_import/` で正常系（lilToon・PhysBone→`avatar_rig`・Expression 展開）および敵対的入力（未知 version・非有限値・循環・上限超過）の fail-closed テストが緑
- [ ] `tools/unity-alchemy-exporter/` に Unity パッケージ構成（`package.json`・`LICENSE`・NDMF ビルド後エクスポーター C# 実装・診断レポート UI・日本語導入／変換手順ドキュメント）が整備されている
- [ ] 書き出したテストアバター（MA 構成相当ベクタ）を [s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md)〜[s-1155](s-1155-avatar-drive-save-and-equipped-persistence.md) 経由で D&D→召喚→着用→lilToon・揺れ物・表情確認まで通せる検証手順と自動結合テスト（Rust 側）が緑
- [ ] 各変更ファイル 500 行以下・`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑
- [ ] [`01_repo_map.md`](../../../0_doc/architecture/current/01_repo_map.md)（トップレベル `tools/` の新設）・[`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) をコードと同一 PR で更新する

---

## 主変更境界

- `tools/unity-alchemy-exporter/`（新設: Unity UPM パッケージ・NDMF フック・Exporter・手順書）
- `client/client-core/src/avatar_import/`（`ALCHEMY_avatar` v1 パーサ・共有テストベクタ）
- `client/app/src/mesh/` · `client/app/src/scene/`（PhysBone→`avatar_rig`・MA Expression 結線）
- [`01_repo_map.md`](../../../0_doc/architecture/current/01_repo_map.md) · [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1155](s-1155-avatar-drive-save-and-equipped-persistence.md) · [次: s-1157](s-1157-dnd-fbx-native-and-blend-bridge.md)
