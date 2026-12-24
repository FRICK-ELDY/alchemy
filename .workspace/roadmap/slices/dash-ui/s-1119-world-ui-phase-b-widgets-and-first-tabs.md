---
id: s-1119
slug: world-ui-phase-b-widgets-and-first-tabs
status: planned
area: [shared-sim, app]
surface: [desktop, vr]
---

# s-1119 — `world_ui` UIX Phase B ウィジェット（`TextField`/IME・`ModalOverlay`・`GridLayout`）と Dash 先行タブ移行

> 対応 Issue: [#1119](https://github.com/FRICK-ELDY/alchemy/issues/1119)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) §8 · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md)

**届ける結果（体感 1 文）:** 空間 UI エンジン `world_ui`（UIX）でテキスト入力・モーダル遮断・グリッド配置が使えるようになり、Dash の `settings` / `exit` / `room` タブが `UiAction` 契約を保ったまま新 UI 系統で動作する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `world_ui` UIX に Phase B ウィジェット（`TextField` + Desktop IME / XR 仮想キーボード入力連携、`ModalOverlay` の背後ヒット遮断、`GridLayout` / `ContentSizeFitter`）を追加する | `system_ui/AdaptedLayout` の完全削除（次スライス [s-1120](s-1120-retire-system-ui-adapted-layout.md) で実施；目標レビュー期日 `2027-06-30`） |
| Dash の先行タブ（`settings` / `exit` / `room`）を既存の `UiAction` 境界を維持したまま `world_ui` UIX パイプラインへ切替え、Desktop / XR 両方で表示・クリック・フォーカス遷移を同等動作させる | `worlds` / `inventory` / `home` / `chrome` / オンボーディングの移行（[s-1120](s-1120-retire-system-ui-adapted-layout.md) の担当） |
| `client/shared-sim` は `#![forbid(unsafe_code)]`・描画非依存を維持し、UI 描画は既存の 1 ドローコール矩形／MSDF テキスト経路を再利用して新規外部クレートを追加しない | リッチテキスト編集（複数フォント混在・HTML レンダリング）や Web Guest DOM UI の書き換え |

## 完了条件

1. `client/shared-sim/src/scene_store/components/ui/` および `client/app/src/world_ui/` に `TextField`（キャレット・選択・Desktop IME 確定文字列・XR 仮想キーボード入力・パスワードマスク表示対応）、`ModalOverlay`（最前面描画と背後ポインタ／レイ貫通遮断）、`GridLayout` / `ContentSizeFitter` を実装する。
2. 新規ウィジェットのレイアウト決定論・オーバーフロー耐性・`ModalOverlay` 貫通拒否・`TextField` 制御文字サニタイズおよび最大文字数上限をユニットテストで固定する。
3. Dash の `settings` / `exit` / `room` タブを `world_ui` UIX へ移行し、操作結果が既存と同じ `UiAction` 列を発火することを Desktop / XR 両経路のテストで検証する。
4. 並走期間管理として [s-1120](s-1120-retire-system-ui-adapted-layout.md) の引退条件・目標レビュー期日（`2027-06-30`）との整合を保ち、`cargo test -p alchemy-shared-sim`・`cargo test -p client`・`cargo clippy --all-targets -- -D warnings` が緑である。
5. [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) と [alchemy-uix-plan.md](../../memo/alchemy-uix-plan.md) を実コードへ同期する。

## 主変更境界

- `client/shared-sim/src/scene_store/components/ui/`（Phase B UI コンポーネント定義・テスト）
- `client/app/src/world_ui/`（レイアウト計算・`TextField` IME/VK 橋渡し・`ModalOverlay` ヒット遮断・描画出力）
- `client/app/src/system_ui/dash/`（`settings` / `exit` / `room` タブの UIX 切替、`UiAction` 境界維持）
- `.workspace/0_doc/architecture/current/10_client_app.md`・`.workspace/roadmap/memo/alchemy-uix-plan.md`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
