---
id: s-1221
slug: texture-mipmaps-and-compression
status: planned
area: [client]
surface: [desktop, vr]
depends_on: [s-1102]
---

# s-1221 — テクスチャの mipmap と圧縮テクスチャ

> 対応 Issue: [#1221](https://github.com/FRICK-ELDY/alchemy/issues/1221)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** 遠くのテクスチャがちらつかず、GPU メモリの使用量も抑えられる。

## 背景

- `client/app/src/material/texture_cache/gpu.rs` は RGBA8 を `mip_level_count: 1` で確保している。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| mipmap を生成し、色空間を正しく扱う | 全形式の即時移行 |
| mipmap 分をテクスチャ予算に含める | assets-server での変換処理 |
| 圧縮テクスチャを採用する場合は、端末が対応する形式を選び、非対応なら RGBA8 に戻す | 圧縮テクスチャの採用そのもの |

## Phase

1. mipmap の生成と予算への反映
2. KTX2 / Basis Universal の導入判断（新規依存は人承認）。採用する場合は client 側で実装する

## 完了条件

- [ ] mipmap が生成され、予算計算に含まれる
- [ ] sRGB とリニアで正しい mipmap になるテストがある
- [ ] 圧縮テクスチャの採否と理由を本スライスに記録する
- [ ] 採用した場合は、形式の選択と RGBA8 へのフォールバックのテストがある
- [ ] [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/app/src/material/texture_cache/`
- `client/app/src/room/texture_fetch.rs`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
