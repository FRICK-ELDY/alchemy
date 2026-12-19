---
id: x00fe
slug: ui-text-cjk-t2
status: done
---

# x00fe — Text T2 / E2-1（CJK Tier2 アトラス・案A・クライアント同梱）

> **ID:** `x00fe` · **slug:** `ui-text-cjk-t2` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x00f9, x00fa, dash_ui_foundation]`  
> **優先度:** 体験本線 **T2 / E2-1**（同一帯）  
> **体感 1 文:** Dash の日本語ラベルがプレースホルダではなく字形として読め、Desktop の IME で入れた CJK も同じ描画経路で見える。

根拠: [feel_edit_experience.md](../feel_edit_experience.md) §4.3 · Expansion E2-1 · Lens §5 危険① · [dash_ui_foundation.md](../dash_ui_foundation.md) §9 · 人承認（2026-11-30）: 案A `cosmic-text` + `etagere`、デフォルト字体は **クライアント同梱のみ**（ワールド配布物に TTF を入れない）

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| 人承認済み依存: `cosmic-text`（`default-features=false`・`std`+`swash`、**fontconfig なし**）と `etagere`。推移は MIT/Apache 系を前提に固定 | `fontconfig` による OS フォント列挙・ユーザー持ち込みフォント（→ UF） |
| 既定 CJK フォールバックは **クライアント同梱の OFL フォント**（NOTICE/OFL 添付）。ワールド配布物へのデフォルト TTF 同梱はしない | ワールド ZIP への Font Software 再配布・フォント単体販売 |
| Tier 2: 表示中グリフだけをオンデマンドラスタ化し **2048² R8 LRU** アトラスへ `etagere` で詰める。**`begin_frame` は surface でフレーム先頭 1 回**；同一フレームの複数 pack でも pin 共有。溢れで allocate 不能なら **ラベル全体を placeholder**（部分欠落は出さない） | 全漢字の事前ベイク・VRAM 無制限・ラベル単位の shape 結果キャッシュ |
| `cosmic-text` で CJK を含むラベルをシェーピングし、Dash `paint_adapter` がプレースホルダではなく glyph prim を出す | Bidi・複雑な文字体系の完全パリティ（foundation: T2 でも Bidi 非保証） |
| Desktop: 既存 IME Commit/Preedit 口（x00fa）で入った CJK が Tier2 経路で描ける | 変換候補ウィンドウの OS ネイティブ見た目の完全再現・キャレット矩形の完成形 |
| XR: Active Focus 1 欄契約を維持。本スライスは **描画側 T2** を主とし、OpenXR 仮想 KB / OS IME 候補ブリッジの完成形は後続 | E2-1 の XR IME 完全ブリッジ・全 OS パリティ |
| `wasm32` の `alchemy-ui-text` は **T1 のみ**（焼き込みアトラス）。Tier2 / 同梱 CJK バイト / cosmic-text はネイティブ（非 wasm）feature | wasm 上での動的 CJK アトラス |
| 新規依存はこの承認範囲に限る。アトラス派生の共有はしない（ローカル生成） | `taffy`・UF2・文言カタログ |

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | スライス発行・依存を workspace に追加（feature `tier2`）。OFL CJK フォント同梱 + NOTICE |
| **S2** | `ui-text`: cosmic-text シェーピング + etagere LRU アトラス API |
| **S3** | `SpatialLensGpu` に Tier2 テクスチャ bind・WGSL `FLAG_TIER2`・`paint_adapter` 配線 |
| **S4** | 契約テスト・roadmap「次の着手」更新（F4 完了 / F5 / XR IME 後続） |

## 完了条件

1. 非 ASCII の Dash ラベルが placeholder 一枚ではなく、Tier2 atlas 由来の MsdfGlyph（raster/tier2 flags）列になるテストがある。
2. Tier2 アトラスが容量超過時に古い割当を解放できる（単体テスト）。
3. `cargo test -p alchemy-ui-text --features tier2` および関連 `cargo test -p client` Green。
4. `wasm32` の `alchemy-ui-text`（default features なし / tier2 なし）が従来どおりビルドでき、サイズ予算を守る。
5. roadmap / feel / foundation の「次の着手」が更新されている。

## 触る予定のファイル

- `client/ui-text/`（tier2・fonts CJK・NOTICE）
- `client/Cargo.toml` / `client/app/Cargo.toml`
- `client/app/src/system_ui/paint_adapter.rs`
- `client/app/src/spatial_lens/{gpu,shaders/instanced_prim.wgsl,msdf}.rs`
- [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_ui_foundation.md](../dash_ui_foundation.md)

← [目次](../README.md) · [feel](../feel_edit_experience.md)
