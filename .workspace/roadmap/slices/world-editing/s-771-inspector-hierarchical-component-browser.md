---
id: s-771
slug: inspector-hierarchical-component-browser
status: planned
area: [client, shared-sim]
surface: [desktop, vr]
depends_on: [s-769]
---

# s-771 — Inspector コンポーネントブラウザの階層パス対応（category_path 駆動）

> 対応 Issue: [#771](https://github.com/FRICK-ELDY/alchemy/issues/771)

**届ける結果（体感 1 文）:** Inspector の「コンポーネントを追加」から `Assets > Procedural Meshes > BoxMesh` のように Resonite 風の階層メニューを辿って Attach でき、新コンポーネント追加時に UI 側を触らずに済む。

根拠: [resonite-component-foundation-plan.md](../../memo/resonite-component-foundation-plan.md)（W15）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `shared-sim` 側の `ComponentSpec::category_path` のみから指定プレフィックス直下の階層ノード（子カテゴリ一覧・直下 `ComponentSpec` 一覧）を決定的に導出。同一階層に両者が混在する場合は「子カテゴリ先頭 → 直下 `ComponentSpec`」の順で表示 | 全文インクリメンタル検索、お気に入り、最近使った履歴 |
| Spatial Lens Attach ブラウザでの階層ドリルダウン・現在パス表示（表示専用パンくず）・1 段階上へ戻る操作（`ACTION_ATTACH_BROWSER_BACK`） | パンくず上の任意祖先セグメントへの直接クリックジャンプ |
| 同一階層の直下子カテゴリ上限（現行 `sub_slot` 4-bit = 16 を維持、超過時は単体テストで検出。拡張が必要になった時点で binding ビット幅を別途見直す） | Resonite 全カテゴリ網羅（未登録の空カテゴリは表示しない） |
| Desktop / VR 双方のクリック・レーザー操作で階層遷移から Attach まで完結し、毎フレーム不要なアロケーションを増やさない | コンポーネント引数付きウィザード／カスタム追加ダイアログ |

## 完了条件

- [ ] `shared-sim` に `category_path` から指定プレフィックス直下の子カテゴリと `ComponentSpec` を決定順で返すクエリ API と単体テスト（混在階層・空カテゴリ除外・直下カテゴリ数 ≤ 16 の検証を含む）がある
- [ ] `client/app/src/spatial_lens/` の Attach ブラウザ状態が単一 `Option<ComponentCategory>` ではなく階層パス状態へ移行し、UI 側にハードコードされた Kind／カテゴリ一覧が残らない
- [ ] 最上位→サブカテゴリ→Attach→1 段階戻るの一連遷移と、子カテゴリ＋直下コンポーネント混在時の表示順・表示専用パンくずが自動テストで検証されている
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) と [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) をコードと同じ PR で更新する
- [ ] Desktop / VR 共通の Spatial Lens レイアウトテストおよび `cargo fmt` / `cargo clippy -- -D warnings` / `cargo test` が緑

## 主変更境界

`client/shared-sim/src/scene_store/components/`（階層クエリ）、`client/app/src/spatial_lens/binding.rs`、`client/app/src/spatial_lens/extract/{bindings.rs,state.rs,layout.rs}`、[10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)、[12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

← [第3波計画](../../memo/resonite-component-foundation-plan.md) · [s-769](s-769-component-registry-modularize.md) · [s-772](s-772-sphere-mesh-and-collider-benchmark.md)
