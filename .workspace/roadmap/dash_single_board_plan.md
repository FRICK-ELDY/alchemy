# Alchemy Dash — 単一空間板への差し替え計画

* **種別**: 体験本線 **U 帯の設計やり直し**（x00f6 / 未マージ U0.1 を戻したあと）
* **前提**: [feel_edit_experience.md](feel_edit_experience.md) · Lens 正本 · G0 `glass.rs`（色トークンは残置）
* **動機**: VR プラットフォームでいちばん見られる面が Dash。ここを Dual（Desktop=overlay / XR=板＋CPU 重ね）で妥協しない
* **空きスライス**: 実装着手時は **`x00f7`** 以降を新規発行（旧 U0.1 草稿は採用しない）

---

## 1. 撤回したもの / 残すもの

| 対象 | 扱い |
|:---|:---|
| [x00f6](slices/x00f6-dash-plate-u0.md) U0（XR 板＋CPU 全面テクスチャ重ね） | **reverted**（コード戻し済） |
| U0.1 Step1 本文 prim 化（未マージ草稿） | **破棄**（採用しない） |
| G0 `glass.rs` 色トークン・Personal Lens Uber-SDF | **残す** |
| L2 Laser Default（Smooth≤0 passthrough 等） | **残す**（U0 コミットに混在していたが板と無関係） |
| XR `dash_quad` CPU テクスチャ 1 枚 | **当面の単一経路**（戻し後の現状） |

---

## 2. 原則（妥協しない契約）

実装スライスを切る前に、これらを破る案は採用しない。

| # | 原則 | 禁止の例 |
|:---|:---|:---|
| P1 | **1 Dash = 1 表現系**（Desktop も XR も同じ空間パネル契約） | Desktop=fullscreen overlay 本線／XR=板本線の恒久 Dual |
| P2 | **描画経路は一本**（板の上に CPU 全面テクスチャを重ねない） | U0 型: `spatial_lens.draw` + `overlays.draw_dash` 同時 |
| P3 | **1 レイアウト = ヒットも見た目も** | `rebuild_*` と `pack_*` の座標手コピー |
| P4 | **dirty のときだけ再構築** | 開放中毎フレームの全文 pack / 無条件 2MB `write_texture` |
| P5 | **文字で prim を爆発させない** | 1 文字 1 `MsdfGlyph` × 毎フレーム × 全画素走査を Dash 本文に直結 |
| P6 | **体感の SSoT は空間** | 「画面専用メニュー」を本線にし、XR だけ別物にする |

**疑いのチェック（実装レビュー用）**

1. Desktop と XR で同じ操作感・同じレイアウト契約か？
2. 描画経路はまだ Dual か？ Dual なら本線ではない。
3. ホットパスに毎フレーム全文再 pack／無制限 prim 走査が増えていないか？
4. 見た目の先行か、開く・指す・読むの体感改善か？

---

## 3. 目標アーキテクチャ（差し替え先）

> **2026-11-29 改訂**: 具体的な土台は [dash_ui_foundation.md](dash_ui_foundation.md) を正本とする。下の「推奨形（空間板 1 枚 + dirty 時ベイク）」は **foundation の描画契約に置き換わった**。
> - **置き換えた理由**: パネルをテクスチャに焼くと解像度が固定され、MSDF の利点（距離・角度によらずくっきり見える）が消える。x00f6 で重かったのは CPU 側（毎フレームの pack と 2MB の upload）であり、GPU のインスタンス描画ではない
> - **新しい契約**: パネルは毎フレーム直接インスタンス描画（1 prim = 1 quad）し、CPU 側（view / layout / paint / instance 書き込み）だけを dirty で止める。テクスチャへのベイクは中距離 LOD1（foundation F5）に限る
> - **第二候補の条件との対応**: dirty ゲート必須 → foundation §3.1・§3.5。本文の prim 予算 → §3.3・§11（無制限の画素ごとの prim ループは §8 で廃止）。ヒット矩形は pack 結果から導出 → §4（HitList と PaintList を同じノードから出す）。Desktop 同時切替 → §10（F2 で旧 CPU Canvas を削除し、新旧を同時に描かない）
>
> 以下は経緯として残す（旧推奨）。

```text
SharedDashLogic / LayoutTree   （定義・ヒット・状態 — 単一）
        ↓ dirty 時のみ
   DashRaster or DashCompose   （本文＋Chrome を 1 枚に焼く / または Shell SDF＋本文テクスチャを「一合成」で出す）
        ↓
   1 × 空間クアッド（Desktop / XR 同じポーズ契約）
```

### 推奨形（現時点の第一候補）

**「空間板 1 枚 + dirty 時ベイク」**

- Shell／大きな Card の角丸・縁は、ベイク時に analytic SDF／既存 glass トークンで焼いてよい（毎フレーム全画素×全 prim ループにしない）
- 本文テキストも同一テクスチャへ（Tier-1 ASCII は当面可。CJK は T2）
- XR / Desktop とも **同じクアッド**を頭前（または同等のアンカー）に出す
- fullscreen Desktop overlay は本線から外す（デバッグ例外にするなら明示）

### 第二候補（条件付き）

**Uber-SDF 板を本線にする**場合の必須条件（満たすまで採用しない）:

- dirty ゲート必須
- 本文はテクスチャ（またはタイル化／prim 予算）— 無制限 per-pixel prim ループ禁止
- ヒット矩形は pack 結果から導出（二重レイアウト禁止）
- Desktop 同時切替（XR だけ先に Dual 再開しない）

---

## 4. 段階（スライス案・未発行）

番号は発行時に `x00f7+` を振る。Wave 名は仮。

| 段階 | 内容 | DoD 要約 |
|:---|:---|:---|
| **U-R0** | 原則の正本化（本文書）＋ x00f6 reverted 明記 | Dual 再開を roadmap が禁止 |
| **U-R1** | Desktop も空間クアッドへ（overlay 本線廃止）。見た目は現行 CPU ラスタのまま可 | P1 達成・入力ヒットをクアッド UV に統一 |
| **U-R2** | dirty ゲート強化（テクスチャ upload / ラスタを変更時のみ） | P4・帯域／CPU 無駄の削除 |
| **U-R3** | glass トークン見た目をベイク経路へ（角丸・縁）。Grok 雰囲気はここで | P2 を保ったまま見た目向上 |
| **U-R4** | レイアウト単一化の硬化（ヒット＝描画矩形のテスト） | P3 |
| **（任意）U-R5** | Uber-SDF 再導入は §3 第二候補の条件を全部満たしてから | 条件未達なら切らない |

**やらない（この計画の外）**

- Fc 拡張（deferred のまま）
- ダミー「1,248 online」等の偽ステータスを本線の体感目標にすること
- T2（CJK/IME）をスキップした「ASCII だけ本番 UI」宣言

---

## 5. x00f6 失敗から学ぶ禁止パターン

1. 「過渡」として **第二レンダラを本番 Dash に直結**し、第一を止めない  
2. 仕様に書いた dirty をコードが守らない  
3. XR だけ板・Desktop は後回し、を「段階」と呼んで Dual を固定化する  
4. 文字を 1 glyph 1 prim で Dash 本文に載せ、Personal Lens と同じシェーダ前提を流用する  

---

## 6. 次のアクション

> **2026-11-29 改訂**: 段階は [dash_ui_foundation.md](dash_ui_foundation.md) §13 の F0〜F5 に置き換えた（U-R との対応は同表に記載）。

1. 本文書と [dash_ui_foundation.md](dash_ui_foundation.md) を feel 「次の着手」から参照する（U-R0 / F0）  
2. **foundation F1** [x00f7](slices/x00f7-ui-core-f1.md) **done**。**F2** [x00f8](slices/x00f8-ui-instanced-f2.md) **done**。**F2.5** [x00f9](slices/x00f9-ui-text-f2.5.md) **done**。**F3** [x00fa](slices/x00fa-ui-desktop-hit-f3.md) **done**。**F4.1** [x00fb](slices/x00fb-ui-settings-view-f4.md) **done**。**F4.2** [x00fc](slices/x00fc-ui-home-exit-view-f4.md) **done**。**F4.3** [x00fd](slices/x00fd-ui-mainhub-room-inventory-f4.md) **done**。**T2** [x00fe](slices/x00fe-ui-text-cjk-t2.md) **done**。**F4 完了** [x00ff](slices/x00ff-ui-paint-adapter-removal-f4.md) **done**。[x0100](slices/x0100-ui-context-radial-view.md) radial view **done**。[x0101](slices/x0101-ui-official-virtual-keyboard.md) 公式仮想 KB **done**。[x0102](slices/x0102-ui-xr-ime-candidate-bridge.md) XR IME **done**。[x0103](slices/x0103-ui-spatial-lens-view-f5.md) F5.1 Lens view **done**。[x0104](slices/x0104-ui-lod1-bake-f5.md) F5.2 LOD1 **done**。次は体験本線後続（Inspector ネット揮発 / Grab 離し / F2 AvatarRig）
3. 旧案の U-R1（Desktop 空間クアッド統一）は foundation F3（Desktop の画面空間描画・`hit.rs` 共有）に吸収した  

← [feel 正本](feel_edit_experience.md) · [目次](README.md)
