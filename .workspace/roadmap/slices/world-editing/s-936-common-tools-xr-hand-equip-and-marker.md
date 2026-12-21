---
id: s-936
slug: common-tools-xr-hand-equip-and-marker
status: planned
area: [client, docs]
surface: [desktop, vr]
depends_on: [s-933, s-935]
---

# s-936 — Common Tools の XR 左右手装備パリティと共通ツール識別整理

> 対応 Issue: [#936](https://github.com/FRICK-ELDY/alchemy/issues/936)

**届ける結果（体感 1 文）:** VR（XR）でも左右それぞれの手で Common Tool（Dev Tool）を Grab → Context `Equip` / `Unequip` し、先端選択から Open Inspector や 3D Gizmo モード切替を利用できる。

根拠: [common-tools-slice-plan.md](../../memo/common-tools-slice-plan.md)（Slice 4）· [Resonite Wiki: Tools](https://wiki.resonite.com/Tools)

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| XR セッション側で左右手（`HandSide::Left` / `HandSide::Right`）ごとに独立した `ToolEquipState` を保持し、Context Radial オーナー手の装備状態に応じて `Equip` / `Unequip` / Dev Tool 固有アクション（`Open Inspector`・`New Entity`・3D Gizmo モード切替）を実行できる | レーザーで手元まで引き寄せて自動 Equip するジェスチャ |
| XR で Dev Tool 装備中のプライマリトリガーによる先端選択（ワールドレイヒット）が既存 Spatial Lens の `Open Inspector` ターゲットへ繋がる（`context_step.rs` の旧 `None` 固定および `"Dev Tool equip is Desktop MVP (s-701)"` を解消） | Tool Shelf（手首プレート）・MultiTool・`ToolSimulator`・Custom Tools |
| ツール識別を `NODE_NAME == "DevTool"` の文字列一致のみに頼らない共通契約へ整理する（既存 `DevTool` Prefab との後方互換も維持、コンポーネント追加が必要な場合も既存 `SceneStore` / `EditSpawnPrefab` 契約内で完結） | 新規ワイヤプロトコル変更・新規依存クレート追加・権限ゲートの緩和 |

## 完了条件

- [ ] XR `XrFrameCore` が左右手別の `ToolEquipState` を保持し、片手の装備・解除・先端選択がもう片手の状態に干渉しないことが単体テストで固定されている
- [ ] XR の `step_context_radial` でオーナー手の `equipped_tool` / `grabbed_tool` が `ContextRadial` へ渡され、`Equip` / `Unequip` / `Open Inspector` / `New Entity` / 3D Gizmo モード切替が動作する
- [ ] XR で Dev Tool 装備中の先端ヒット選択 → `Open Inspector` の経路と、非 live エンティティ／ルーム退出時の状態クリアがテストで固定されている
- [ ] ツール種別識別（`identify_common_tool` 相当）が単一ヘルパーに集約され、Desktop / XR で同一ロジックを共有している
- [ ] `architecture/current/10_client_app.md`（コンポーネント追加がある場合は `shared-sim` 該当文書も）を同一 PR で更新する
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/tools/`（共通ツール識別・手別ヘルパー）
- `client/app/src/surface/xr/core/frame/{mod.rs,context_step.rs,lifecycle.rs}`（必要に応じて小モジュール分割）
- `client/shared-sim/src/scene_store/components/`（共通ツールマーカーを導入する場合のみ）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)

← [設計計画書](../../memo/common-tools-slice-plan.md) · [s-935](s-935-common-tools-context-radial-equip-and-actions.md)
