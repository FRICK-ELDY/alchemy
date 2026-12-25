---
id: s-1152
slug: avatar-lip-sync-and-expression-runtime
status: planned
area: [app, docs]
surface: [desktop, vr]
depends_on: [s-1149, s-1150]
---

# s-1152 — 音声連動リップシンク・自動瞬き・Expression（表情／MA トグル）クライアントローカル駆動

> 対応 Issue: [#1152](https://github.com/FRICK-ELDY/alchemy/issues/1152)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [voice-safety.md](../../../0_doc/architecture/current/flows/voice-safety.md) · [s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md)

**届ける結果（体感 1 文）:** マイクや他ユーザーの音声に合わせて追加帯域ゼロで口パク（リップシンク）と自然な瞬きが動き、VRM 表情プリセットや Modular Avatar 由来トグルも破綻なく切り替えられる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 既存の `client/voice-bus/`（自マイク送信 RMS およびリモート受信話者 RMS / 軽量帯域エネルギー）から、追加の Zenoh ワイヤ帯域を一切使わずに VRM 標準 Viseme（`aa` / `ih` / `ou` / `ee` / `oh`）の BlendShape 重みをクライアントローカルで毎フレーム 0 アロケーション評価する | 生体アイトラッキング／フェイストラッキングカメラ専用 SDK の直接統合 |
| 決定論的タイマーによる自動瞬き（`blink`）と、VRM Expression プリセット（`happy` / `angry` / `sad` / `relaxed` / `surprised` 等）および Modular Avatar 由来 Expression トグルのローカル適用・排他／オーバーライド調停（`overrideBlink` / `overrideMouth` 準拠で目・口の二重加算破綻を防止）を `[0.0, 1.0]` 有限値クランプ付きで実装する | 音声内容の保存・外部送信・AI 音声認識による感情自動推定 |
| 音声安全・プライバシー契約との厳格連動：自マイクミュート時・未発話時・相手ミュート／ブロック時・Safe Mode 非フレンド遮断時・パーソナルスペース完全減衰時はリップシンク重みを即座に `0.0` へ戻す | カスタム Animator ステートマシン全体の完全エミュレーション（初版は Expression / BlendShape / Submesh 表示トグルまで） |
| 評価済み BlendShape 重みを [s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) の GPU BlendShape 描画パスへ直接供給し、退室・アバター切替時に状態を即時クリアする | 新規外部クレート追加 |

---

## 設計境界・契約

- **音声バスとの疎結合（層間インターフェース原則遵守）**:
  - `voice-bus` / `audio-core` にアバター固有概念（BlendShape 名や VRM 型）を持ち込まない。音声側は既存の話者 RMS / 最小限の正規化振幅スナップショット（`Copy`・ロックフリー／非ブロッキング読み取り）だけを公開し、アバター層がそれを Viseme 重みへ変換する。
- **Expression 競合解決規則**:
  - 優先度: アクティブ Expression プリセット（`overrideMouth` / `overrideBlink` 指定時） ＞ 音声リップシンク / 自動瞬き。
  - すべての出力重みは `if w.is_finite() { w.clamp(0.0, 1.0) } else { 0.0 }` で fail-closed 正規化。

---

## 完了条件

- [ ] `client/app/src/scene/`（アバター表情・リップシンクモジュール、二層分割・各 500 行以下）に音声 RMS→Viseme 変換、自動瞬き、VRM Expression / MA トグル合成・排他クランプが実装されている
- [ ] 単体テストで ① 無音／ミュート／ブロック／Safe Mode 時の Viseme `0.0` 固定 ② `overrideBlink` / `overrideMouth` による二重加算防止 ③ 非有限値・負数・`>1.0` の fail-closed クランプ ④ アバター切替・退室時の状態リセットを検証している
- [ ] [s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) の GPU BlendShape 描画パスへ定常 0 アロケーションで結線され、既存音声テスト（`voice-bus` / `audio-core`）が一切回帰しない
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/app/src/scene/avatar_rig/`（または `client/app/src/scene/avatar/` 新設サブモジュール：リップシンク・瞬き・Expression）
- `client/app/src/voice/`（既存の非ブロッキング話者レベル参照の読み取り接続）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1151](s-1151-humanoid-ik-contract-and-solver.md) · [次: s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md)
