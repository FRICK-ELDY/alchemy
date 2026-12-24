---
id: s-1093
slug: material-cpu-slot-pool-recycle
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-1092]
---

# s-1093 — `MaterialTableCpu` の CPU 側マテリアル／Dual-AST スロットへの世代付きリサイクルプール適用

> 対応 Issue: [#1093](https://github.com/FRICK-ELDY/alchemy/issues/1093)

**届ける結果（体感 1 文）:** 部屋内で Dual-AST シェーダーやマテリアルが頻繁に増減・編集されても、`MaterialTableCpu` 内の `String` / `Vec<u8>` ステージングバッファの再確保・Drop 連鎖によるスパイクが起きにくくなり、90〜120Hz VR 描画のフレーム間隔が安定する。

根拠: [vrooom-inspired-engine-optimizations-plan.md](../../memo/vrooom-inspired-engine-optimizations-plan.md)（Slice 3）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `s-1092` の `alchemy-pool::SlotPool`（`alloc_reused` / `remove_recycle` による in-place 再利用と 24-bit 世代ハンドル検証）を、`client/app/src/material/cpu.rs`（`MaterialTableCpu`）および `dual_ast.rs` で内部に可変ヒープバッファを保持する具体的な CPU スロット — ① `DualAstShaderEntry`（`wgsl: String`・`default_uniform_bytes: Vec<u8>`）、② `DualAstMaterialInstance`（`uniform_bytes: Vec<u8>`） — の管理へ**新旧並走を残さず全面置換**で適用する | 不変 `wgpu` ハンドル（`wgpu::BindGroup` / `wgpu::Texture` / `wgpu::RenderPipeline` / `wgpu::Buffer`）を複合キー `HashMap` 等で保持する `ToonBindGroupCacheIndex`・`TextureCacheIndex`（`GpuTextureCache`）・`DualAstGpuBinding`（`scene/gpu/dual_ast_pipeline.rs`）・`AsyncPsoCacheCore` への適用（in-place バッファ再利用が成立せず間接層だけ増えるため対象外） |
| 要素削除・シェーダー再抽出・ルーム切替・退出時に旧世代ハンドルへの誤参照を fail-closed で拒否し、待機中／失敗時／未設定時の既存フォールバック（標準 PBS / 1×1 デフォルト）を一切弱めない | GPU ドライバ内部の VRAM アロケーションや `wgpu` クレート内部実装の改変、テクスチャ永続キャッシュ |
| `remove_recycle`（`wgsl.clear()` / `default_uniform_bytes.clear()` / `uniform_bytes.clear()` で容量維持）→ `alloc_reused` サイクルにより、連続生成・破棄・再利用および定常ドラッグスクラブ更新時のヒープ再確保が抑止されることを単体テストおよびマイクロベンチマークで検証する | `SimArena` / `SceneStore` 側のデータ構造変更 |

## 完了条件

- [ ] `client/app/Cargo.toml` に `alchemy-pool`（in-repo path 依存）を接続し、`MaterialTableCpu`（`material/cpu.rs`・`material/dual_ast.rs`）の `DualAstShaderEntry` / `DualAstMaterialInstance` スロット管理を `SlotPool`（`alloc_reused` / `remove_recycle`）へ置換する
- [ ] 削除・再利用・ルーム切替後に旧世代ハンドルが必ず fail-closed で無効化される単体テストが緑
- [ ] 連続生成・破棄・再利用サイクルで再利用スロット内部の `wgsl` / `default_uniform_bytes` / `uniform_bytes` の `capacity()` が保持され（再確保ゼロ）、定常フレーム再確保ゼロを維持することを単体テストで確認する
- [ ] 既存の `material/`・`scene/gpu/`・`dual_ast` 非同期 PSO・`lilToon` 全テストが退行なく緑
- [ ] `architecture/current/{09_client_workspace.md,10_client_app.md}` および保証表 `architecture/client.md` を確認し、構成・保証が変わる箇所をコードと同じ PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/Cargo.toml`
- `client/app/src/material/`（`cpu.rs`, `dual_ast.rs`）
- [`09_client_workspace.md`](../../../0_doc/architecture/current/09_client_workspace.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`client.md`](../../../0_doc/architecture/client.md)

← [設計計画書](../../memo/vrooom-inspired-engine-optimizations-plan.md) · 前: [s-1092](s-1092-generational-pool-and-lockfree-primitives.md)
