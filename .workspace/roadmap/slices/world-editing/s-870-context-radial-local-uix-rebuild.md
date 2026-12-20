---
id: s-870
slug: context-radial-local-uix-rebuild
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-868, s-869]
---

# s-870 — Context Radial メニューのローカル UIX 再構築と architecture 更新（Wave 5）

> 対応 Issue: [#870](https://github.com/FRICK-ELDY/alchemy/issues/870)

**届ける結果（体感 1 文）:** Context Radial メニューがネットワーク通信ゼロのローカル UIX コンポーネント（`Canvas` + `ArcLayout` + `OutlinedArc` + `Button` + `Text`）で描画・操作され、Desktop / XR 双方で従来の全機能と磁気吸着・リリースクリックの体感を維持したまま美しい扇形リングになる。

根拠: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md)（Wave 5）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 非ネットワークのローカル専用 `SceneStore` + 共通 `UixEngine` による Context Radial 構築（ネットワーク送信 0 Byte・ログイン前／切断中も動作） | Dash（`system_ui`）全画面の UIX 再構築（後続 Phase B） |
| Release-to-click・XR 磁気吸着（Stickiness / Press-Lock）・Leave-pad 自動クローズ・全アクション（Save / Duplicate / New Entity / Undo / Redo / Inspector / Scale）の既存パリティ | サブメニュー階層や複数ユーザーへのラジアル共有表示 |
| 旧 `build_context_view`（`AdaptedLayout` 手書き描画）の廃止と二重保守の解消 | `system_ui` 側の `AdaptedLayout` 廃止（Phase B） |
| [`architecture/current/`](../../../0_doc/architecture/current/README.md) の最終整合（[`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)）。Wave 1〜4 で各 PR が更新済みの箇所に、Context Radial の構成変更を反映 | 認証・権限・SoftLease・検疫の緩和 |

## 完了条件

- [ ] `client/app/src/context_radial/` がローカル `SceneStore` + `UixEngine`（`Canvas` → `ArcLayout` → 各項目 `OutlinedArc` + `Button` + `Text`、中央ハブ、ステータス、クロスヘア）で動作し、旧 `build_context_view` が削除されている
- [ ] Context Radial の既存ユニットテスト群（Release-to-click、Grab 中の Save/Duplicate 表示、Disabled 時の status、Miss クリア、Undo/Redo/Scale/New Entity/Inspector 発火、Hand re-anchor）が新 UIX 実装上で全緑
- [ ] Desktop（MMB/T トグル・カーソル/ルック照射・Leave-pad クローズ）と XR（片手/両手再アンカー・磁気吸着・Press-Lock・Save 進行中維持）の双方でビルド・テスト緑
- [ ] [`architecture/current/`](../../../0_doc/architecture/current/README.md) の `07_protocol.md` · `10_client_app.md` · `12_shared_sim.md` が Wave 1〜5 の保証・非保証と整合している（各 Wave の PR で更新済みであることを確認）
- [ ] `cargo fmt` / `clippy -D warnings` / `check-pr-hygiene.sh` / 全関連テストが通る

## 主変更境界

- `client/app/src/context_radial/`
- `client/app/src/surface/desktop/app_frame/context_radial.rs` · `client/app/src/surface/desktop/gpu.rs`
- `client/app/src/surface/xr/core/frame/{context_step.rs,ui_pack.rs}`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [Alchemy UIX 計画](../../memo/alchemy-uix-plan.md) · [s-868](s-868-uix-interactions-volatile-preview.md) · [s-869](s-869-uix-outlined-arc-and-arc-layout.md)
