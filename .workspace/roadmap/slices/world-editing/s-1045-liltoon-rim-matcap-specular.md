---
id: s-1045
slug: liltoon-rim-matcap-specular
status: planned
area: [protocol, shared-sim, client, docs]
surface: [desktop, vr]
depends_on: [s-1044]
---

# s-1045 — lilToon リムライト・MatCap ブレンド・光沢（Specular）拡張

> 対応 Issue: [#1045](https://github.com/FRICK-ELDY/alchemy/issues/1045)

**届ける結果（体感 1 文）:** `LilToonMaterial` で逆光リム・リムシェード・MatCap（加算／乗算／スクリーン合成＋マスク）・Toon 光沢（Specular 境界／ぼかし／強度）を Inspector から調整して描画できる。

根拠: [shader-dual-ast-and-liltoon-plan.md](../../memo/shader-dual-ast-and-liltoon-plan.md)（Slice 6）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `LilToonMaterial` にリム（色・強度・べき乗・境界・ぼかし・逆光方向マスク・リムシェード強度）、MatCap（`MatCapTex` 参照・色・強度・合成モード `0=Add / 1=Multiply / 2=Screen`・マスク強度）、光沢（Specular 色・強度・境界・ぼかし・金属度寄与）のフィールドを追加する | 異方性ハイライト（天使の輪専用 UV 展開）・ファー・屈折・Gem・AudioLink |
| `MaterialToonUniform` の 16B アラインおよび `sanitized()` 境界クランプを維持し、MatCap 合成 3 モード・逆光リム・Toon Specular がすべて Linear 空間で非 NaN 評価される | Opaque / Cutout / Transparent とカリング・アウトライン拡張（[s-1046](s-1046-liltoon-alpha-cull-outline.md)） |
| 既存のマテリアル（新フィールド未設定）が安全な既定値へ解決され、後方互換性を壊さない | 焼き込み Reflection Probe Cubemap との環境反射統合（R3 領域） |

## 完了条件

- [ ] `protocol/src/edit_field_ids.rs`・`known.rs` にリム・MatCap・光沢フィールドが帯域 `3900..=3999` 内で追加され、検証テストが緑
- [ ] `client/client-core/src/material.rs` の `MaterialToonUniform` アラインメント／`offset_of!`／`sanitized()`（非有限値・未知 MatCap ブレンドモードの fail-closed クランプ）テストが緑
- [ ] `client/app/src/shader_toon.wgsl` で逆光リム・リムシェード・MatCap 3 合成モード・Toon Specular が実装され、wgpu シェーダーモジュール検証テストが緑
- [ ] `architecture/current/10_client_app.md` を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/edit_field_ids.rs` · `protocol/src/edit_field/known.rs`
- `client/client-core/src/material.rs`
- `client/shared-sim/src/scene_store/components/assets/materials/lil_toon.rs`
- `client/app/src/material/{mod.rs,tests.rs}` · `client/app/src/shader_toon.wgsl`
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/shader-dual-ast-and-liltoon-plan.md) · [s-1044](s-1044-liltoon-texture-slots.md) · [s-1046](s-1046-liltoon-alpha-cull-outline.md)
