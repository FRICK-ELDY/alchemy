---
id: s-904
slug: hierarchy-node-collapse
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-887]
---

# s-904 — インスペクターのヒエラルキーで子を持つオブジェクトを折りたたみ・展開できるようにする

> 対応 Issue: [#904](https://github.com/FRICK-ELDY/alchemy/issues/904)

**届ける結果（体感 1 文）:** コンポーネントカードと同様に、ヒエラルキー上で子を持つオブジェクトのシェブロンをクリックして配下のツリーを折りたたみ・展開できる。

根拠: [inspector-grab-ref-and-hierarchy-plan.md](../../memo/inspector-grab-ref-and-hierarchy-plan.md)（Slice 1）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `SpatialLensState` にパネル単位・クライアントローカルの `collapsed_entities: HashSet<u32>`（0-Byte 同期なし）を持ち、複数枚共有インスペクター（s-887）間で折りたたみ状態が干渉しない | 折りたたみ状態のルーム共有同期（`SceneStore` への永続化・他ユーザーへの反映） |
| `binding.rs` に非 Inspector 空間（Bit 31 = `0`）の折りたたみトグル用ビット（例: Bit 30 = `HIERARCHY_COLLAPSE_BIT`）を導入し、既存ヒエラルキー行バインディングおよび Inspector ビットと一切衝突しないエンコード／デコードを保証する | ヒエラルキー行からの参照グラブおよびドロップ Reparent（[s-905](s-905-inspector-grab-reference-bind.md) / [s-906](s-906-hierarchy-grab-drop-reparent.md)） |
| `frame_view/mod.rs` のフラット化で `collapsed_entities` に含まれるエンティティの子孫を DFS スキップしつつ `has_children: true` を維持する（検索フィルタ入力中はマッチした子孫を隠さないよう折りたたみをバイパスする） | 親の折りたたみに伴う 3D シーン上の表示／物理状態の変更（あくまでインスペクター上のツリー表示のみ） |
| `hierarchy_pane.rs` で `has_children == true` の行に `chevron_right` / `chevron_down` トグルボタンを描画し、トグルクリック時は選択エンティティを変更せず折りたたみのみ反転する。非 live になった ID はキャッシュ更新時に自動 prune しスクロール範囲をクランプする | `protocol/`・`host-server/` ワイヤ変更および `read_only` 権限ゲートの緩和 |

## 完了条件

- [ ] `client/app/src/spatial_lens/binding.rs`（および `extract/bindings.rs`）に `encode_hierarchy_collapse_binding` / `decode_hierarchy_collapse_binding` が追加され、既存のヒエラルキー行バインディング・Inspector バインディングと衝突しないラウンドトリップ単体テストが緑
- [ ] `client/app/src/spatial_lens/frame_view/mod.rs` が折りたたみ集合を受け取り（既存互換ラッパ維持または呼び出し統一）、折りたたまれたエンティティの配下をスキップし再展開で元の DFS 順序どおり復帰するテスト、および検索フィルタ中は子孫がマッチ表示されるテストと既存 5,000 ノード性能テストが緑
- [ ] `client/app/src/spatial_lens/extract/layout/hierarchy_pane.rs` で `has_children` 行のみ `chevron_right` / `chevron_down` トグルボタンが描画され、子を持たない行には余計なトグルが出ないこと、トグルクリックで選択エンティティを変えずに折りたたみ状態のみ反転することがテストで緑
- [ ] 複数枚共有インスペクター（s-887）でパネル A の折りたたみがパネル B に波及しないこと、削除（非 live 化）されたエンティティ ID が `collapsed_entities` から prune されること、折りたたみ後にスクロールオフセットが範囲外にならないことのテストが緑
- [ ] `architecture/current/10_client_app.md` の `spatial_lens/` 節を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/spatial_lens/binding.rs`
- `client/app/src/spatial_lens/frame_view/{mod.rs,tests.rs}`
- `client/app/src/spatial_lens/extract/{bindings.rs,layout/hierarchy_pane.rs,state/{model.rs,click.rs},tests.rs}`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/inspector-grab-ref-and-hierarchy-plan.md) · [s-905](s-905-inspector-grab-reference-bind.md)
