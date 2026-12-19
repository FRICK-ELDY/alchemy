---
id: x0104
slug: ui-lod1-bake-f5
status: done
---

# x0104 — Spatial UI LOD1 bake（foundation F5.2）

> **ID:** `x0104` · **slug:** `ui-lod1-bake-f5` · **status:** `done` · **area:** `[client, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x0103, dash_ui_foundation]`  
> **優先度:** 体験本線 **U 帯 / foundation F5.2**  
> **体感 1 文:** 離れたワールド板は中距離で 1 枚のベイク板になり、近づくと再び細かい UI が戻る（境界でチラつかない）。

根拠: [dash_ui_foundation.md](../dash_ui_foundation.md) §3.2 · §8 · §13 F5.2 · アーキ §4.5（距離帯） · [feel_edit_experience.md](../feel_edit_experience.md) · [dash_single_board_plan.md](../dash_single_board_plan.md)

> **Dash / 公式 KB / IME 候補は LOD0 固定。** XR Personal Lens 新規配線・G1 blur・`GpuPanelHeader` 96B 拡張はしない。

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| ワールド固定パネルの距離→LOD0/1/2＋ヒステリシス | Dash / 公式 KB / IME 候補の LOD1（常時 LOD0） |
| LOD1: 同一 prim パイプラインで offscreen ベイク（mip）→ textured 1 quad。再ベイクは **enter LOD1** または **`dimensions` 変化**のみ。bake VP は専用 `bake_frame_buf`（display `frame_buf` と非共有）。同時ベイク枠は **`BAKE_POOL`(=4)** | 毎フレーム DirectNumber ライブ更新（LOD1 中は **凍結＝古いままが正**。prim dirty では再ベイクしない）。**5 枚超の同時 LOD1**（steal → bake/direct ちらつき） |
| 裏面 → LOD2 | XR への Personal Lens 新規配線・G1 blur |
| ヒットは既存 OBB（LOD 非依存） | 新規依存クレート・Header サイズ変更 |
| Context radial は本スライスでは LOD0 固定 | |

### 距離・ヒステリシス

```text
prev=0: d >= 3.5 → 1
prev=1: d <  2.5 → 0 ; d >= 11.0 → 2
prev=2: d <  9.0 → 1
背面（panel forward · to_camera <= 0）→ 強制 2
```

---

## ステップ

| Step | 内容 |
|:---|:---|
| **S1** | 本スライス発行・roadmap「次の着手」を x0104 へ（**done**） |
| **S2** | `lod.rs` ヒステリシス選択＋Personal Lens `lod_level` 配線（**done**） |
| **S3** | BakeSlot プール・ベイク pass・`fs_lod1` / `lod1_pipeline`・draw 分岐（**done**） |
| **S4** | Desktop 配線・テスト Green・done・次着手を後続へ（**done**） |

## 完了条件

1. Personal Lens が距離ヒステリシス付きで LOD0↔1↔2 を切り替える（裏面は 2）。
2. LOD1 表示がベイク 1 quad（mip 付き）であり、クリーンフレームで再ベイクしない。
3. Dash / KB / 候補は LOD0 のまま。
4. `GpuPanelHeader` サイズ不変・新規クレートなし。
5. 関連 `cargo test -p client` Green。feel / foundation / README の次が後続候補。

## 触ったファイル

- `client/app/src/spatial_lens/{lod,gpu,shaders/{instanced_prim,lod1_plate,mip_blit}.wgsl,mod,extract}.rs`
- `client/app/src/surface/desktop/mod.rs`
- [dash_ui_foundation.md](../dash_ui_foundation.md) / [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md) / [dash_single_board_plan.md](../dash_single_board_plan.md)

← [目次](../README.md) · [foundation](../dash_ui_foundation.md) · [x0103](x0103-ui-spatial-lens-view-f5.md)
