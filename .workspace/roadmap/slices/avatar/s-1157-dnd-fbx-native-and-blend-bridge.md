---
id: s-1157
slug: dnd-fbx-native-and-blend-bridge
status: planned
area: [app, docs]
surface: [desktop]
depends_on: [s-1149, s-1153]
---

# s-1157 — FBX ネイティブ読込と `.blend` ローカル Blender CLI 安全変換ブリッジによる D&D アバター化（第二目標補完）

> 対応 Issue: [#1157](https://github.com/FRICK-ELDY/alchemy/issues/1157)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) · [s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** `.vrm` / `.glb` / `.gltf` に加えて `.fbx` と `.blend` ファイルも Alchemy の Desktop 画面へドラッグ＆ドロップするだけでアバター構成を自動判定し、目の前にアバターとして召喚できる。

---

## 新規依存パッケージ・セキュリティ事前ゲート（着工前必須）

- **`.fbx` ネイティブ読込の外部クレート判断**: `.fbx`（バイナリ／ASCII）をクライアント内でネイティブにパースするために新規外部 Rust クレート（例: `fbxcel` / `fbxcel-dom` 等）を導入する場合は、着工前に `.cursor/rules/guardrails.mdc` に従い **人間による依存パッケージ追加の明示承認** を取得すること（ライセンス互換・`cargo deny`・`unsafe` 監査・メモリ上限対応を確認）。承認前は純 Rust 最小サブセット調査または人手承認待ちで停止する。
- **`.blend` の外部実行隔離**: `.blend` ファイルは悪意ある自動実行 Python スクリプト（`auto-run`）を内包しうるため、Blender CLI 呼び出し時は **任意スクリプト自動実行を完全に無効化** し、固定同梱の変換スクリプトのみをタイムアウト・サイズ上限・環境変数サニタイズ付きで実行する。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `.fbx` のクライアント内ネイティブ読込：SkinnedMesh（頂点・法線・UV0・4 ボーン影響ウェイト）・ボーン階層・BlendShape・埋め込み／同一ディレクトリ相対テクスチャを抽出し、[s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) の共通中間モデル＆アバター構成判定（Humanoid 名マッピング）と [s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md) の正規化 GLB 召喚パイプラインへ合流する | FBX のプロプライエタリ NURBS・カスタムマテリアルノードグラフ・非標準独自プラグインデータの完全再現 |
| `.blend` のローカル Blender CLI 安全変換ブリッジ：D&D 時に端末上の Blender CLI（設定パスまたは安全な標準パス検出）を `--background --factory-startup --disable-autoexec --python-exit-code 1` で起動し、固定変換スクリプトで一時隔離ディレクトリへ GLB 出力 → 出力を `AssetDecodeBudget` で検証のうえ既存 [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) / [s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md) パイプラインへ合流する | Blender 本体バイナリの Alchemy 配布物への同梱、および `.blend` 内の任意ユーザー Python スクリプト実行 |
| `.blend` 変換時の堅牢なプロセス境界：親の資格情報・不要環境変数をクリア、`--disable-autoexec` を常時強制、ハードタイムアウト（例: 60 秒）超過時は子プロセスを確実にキル＆回収、出力バイト上限・一時ディレクトリの成功／失敗問わず確実削除、Blender 未導入時はクラッシュせず設定／導入案内トーストを表示する | クラウドサーバー上でのリモート `.blend` 変換（サーバー攻撃面拡大を避けローカル完結とする） |
| 敵対的 `.fbx`（巨大圧縮ストリーム・不正ボーン参照・`NaN`/`Inf`・外部パストラバーサルテクスチャ参照）および不正 `.blend`（タイムアウト・巨大出力・空出力・非アバター出力）を fail-closed 拒否する | — |

---

## 設計境界・契約

- **全 5 拡張子の統一合流アーキテクチャ**:
  - `.vrm` / `.glb` / `.gltf` → 直接 [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) デコーダ
  - `.fbx` → ネイティブ FBX 抽出器 → 正規化 GLB バイナリ → [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) デコーダ
  - `.blend` → ローカル Blender CLI 隔離ブリッジ → 一時 GLB バイナリ → [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) デコーダ
  - どの形式から入っても `assets-server` へ保存・同期される成果物は **検証済みの正規化 GLB / VRM バイナリ** に一本化されるため、他クライアントや `assets-server` の受信攻撃面を一切増やさない。

---

## 完了条件

- [ ] `.fbx` 用の新規外部クレート導入有無が確定し、導入する場合は人間承認記録および `cargo deny` 緑を満たしている
- [ ] `client/app/src/avatar_import/fbx/`（二層分割・各 500 行以下）に FBX SkinnedMesh・Humanoid 骨格・BlendShape・テクスチャ抽出と正規化 GLB 変換が実装され、正常系（Humanoid FBX / 非アバター FBX）および敵対的入力（パストラバーサル・サイズ超過・破損バイナリ・`NaN`）のテストが緑
- [ ] `client/app/src/avatar_import/blend_bridge/`（二層分割・各 500 行以下）に Blender CLI 隔離ランナー（`--disable-autoexec` / `--factory-startup` / 環境変数サニタイズ / タイムアウト強制回収 / 出力サイズ上限 / 一時ファイル確実削除 / 未導入時案内）が実装され、コマンド構築・タイムアウト・未検出・サイズ超過の自動テストが緑
- [ ] Desktop D&D（[s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md)）から `.glb` / `.gltf` / `.vrm` / `.fbx` / `.blend` 全 5 拡張子が統一ハンドラへ接続されている
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test -p client` が緑
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/app/src/avatar_import/fbx/`（新設: FBX ネイティブ抽出・正規化）
- `client/app/src/avatar_import/blend_bridge/`（新設: Blender CLI 隔離ランナー・固定変換スクリプト）
- `client/app/src/surface/desktop/winit_handler/`（D&D 対象拡張子 `.fbx` / `.blend` 追加）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1156](s-1156-modular-avatar-unity-ndmf-exporter.md)
