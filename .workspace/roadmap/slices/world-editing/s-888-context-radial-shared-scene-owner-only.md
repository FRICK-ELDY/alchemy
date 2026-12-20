---
id: s-888
slug: context-radial-shared-scene-owner-only
status: planned
area: [shared-sim, client, host, docs]
surface: [desktop, vr]
depends_on: [s-870]
---

# s-888 — Context Radial の共有 SceneStore 化（他者可視化・個人のみ操作可）

> 対応 Issue: [#888](https://github.com/FRICK-ELDY/alchemy/issues/888)

**届ける結果（体感 1 文）:** ルーム内で非特権ユーザー（`CoEditor`）も含め Context Radial を開いて他ユーザーへ見せ・使い方を教えられつつ、ボタンを押したり開閉したりできるのは開いた本人のみに厳格に限定される。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 6・§6 承認済み）

---

## 承認済みの権限ルール（`acl.rs` / `listener.rs` 拡張仕様・2026-12-20 承認）

1. **非特権ユーザー（`EditAuthLevel::CoEditor`）による `EDIT_SCOPE_OWNER_SUB` の付与と識別契約**:
   - Context Radial ルート識別用のマーカーコンポーネント `ComponentKind::ContextRadialRoot = 30`（フィールドなし、帯域 `3000..=3099` 予約）を `shared-sim` に登録する。
   - **`SpawnPrefab` Op による新規生成かつルート Slot が `ContextRadialRoot` を持ち、`EDIT_SCOPE_OWNER_SUB == editor_sub`（ルート Slot のみ）である場合に限り、`CoEditor` による付与を許可**する。
   - 既存エンティティへの `SetField` 後付け、`Batch` 経由の分割付与、他人の `sub` の指定、`ContextRadialRoot` を持たない新規 Slot への付与はすべて fail-closed で拒否する。
   - `view-only` な `guest`（`…/edit` 前段で `AUTH` 拒否されるセッション）は権限を広げず、現行のローカル `SceneStore` フォールバックを維持する（`guest` への権限付与配線は将来のルーム権限システム側で扱う）。
2. **Host / world owner（`EditAuthLevel::Privileged`）の例外（案 A）**:
   - `ContextRadialRoot` 配下に対する**操作（ボタン押下・開閉・`SetField`・`AttachComponent`・`Reparent` 等）は `Privileged` を含め開いた本人のみに限定**する。現行 `client/host-server/src/edit/listener.rs` の `Privileged` バイパスを修正し、`process_proposal` 経路でも `ContextRadialRoot` 配下の操作 Op を fail-closed 拒否する。
   - モデレーション・残留ゴースト掃除のための **`Despawn`（削除）に限り `Privileged` の例外を許可**する。
   - 通常の S22 ゾーン（`ContextRadialRoot` を持たない `EDIT_SCOPE_OWNER_SUB` サブツリー）に対する `Privileged` 上書きは従来どおり維持する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ルーム接続時（`Privileged` / `CoEditor`）、Context Radial を共有 `SceneStore` 上の UIX ツリー（ルートに `ContextRadialRoot` + `Canvas` + `ArcLayout` + `OutlinedArc` + `Button` + `Text`）として構築し、他ユーザーからも開閉・位置・選択状態を視認できるようにする | 他ユーザーによるボタン押下・開閉・掴み操作（非許可） |
| ルート Slot に開いた本人の `sub` を `EDIT_SCOPE_OWNER_SUB` として設定し、クライアント側ポインタ判定（非所有者は無効化）と `host-server/src/edit/{acl.rs,listener.rs}` の承認済みルールの二段で、所有者以外の操作（`Privileged` の操作 Op を含む）を fail-closed に拒否し、`Despawn` のみ `Privileged` 例外を許可する | 承認範囲を超える `EDIT_SCOPE_OWNER_SUB` 付与の緩和（既存 Slot への後付け・他人の `sub` 指定・`ContextRadialRoot` 以外の Slot への付与）や、`view-only` な `guest` に対する `…/edit` 開放 |
| 退出・切断時に当該ユーザーの共有 Context Radial Slot を片付け、ゴーストメニューを残さない | 認証・署名検証・SoftLease・検疫の緩和 |
| 未接続・ログイン前・オフライン・`view-only` セッション時は [s-870](s-870-context-radial-local-uix-rebuild.md) のローカル専用 `SceneStore` 経路へフォールバックし、既存機能パリティ（Release-to-click・XR 磁気吸着・Leave-pad 自動クローズ・全アクション）を維持する | ツール／アイテムからのメニュー項目 Install 機構本体やサブメニュー階層（将来の拡張先） |

## 完了条件

- [ ] `client/shared-sim/src/scene_store/components/{catalog.rs,ui/}` に `ComponentKind::ContextRadialRoot = 30` が登録されている
- [ ] `client/host-server/src/edit/{acl.rs,listener.rs}` が承認済みルール（1. `CoEditor` の `SpawnPrefab` かつルート `ContextRadialRoot` 付き・`EDIT_SCOPE_OWNER_SUB == editor_sub` に限る許可、2. `process_proposal` 経路を含め `ContextRadialRoot` 配下への操作 Op は `Privileged` も含め本人以外を fail-closed 拒否し `Despawn` のみ `Privileged` 許可、3. 通常 S22 ゾーンは従来どおり `Privileged` 上書き維持）を実装している
- [ ] `client/host-server/src/edit/tests.rs` に正常系・異常系テスト（`CoEditor` による自分の `ContextRadialRoot` `SpawnPrefab` 許可、既存 Slot への後付け拒否、他人の `sub` 指定拒否、新規 `SpawnPrefab` かつ自分の `sub` 指定だが `ContextRadialRoot` 無し通常 Slot への付与拒否、`process_proposal` 経路での `Privileged` による他人 `ContextRadialRoot` 操作 Op 拒否／`Despawn` 許可、既存 S22 テストの回帰なし）が追加され全緑
- [ ] ルーム接続状態で Context Radial を開くと、共有 `SceneStore` 上に `ContextRadialRoot` と `EDIT_SCOPE_OWNER_SUB = <local_sub>` を持つ UIX ツリーが生成・表示され、他クライアントでも同じ位置・状態で描画される
- [ ] 非所有者（別の `sub`、`Privileged` を含む）のクライアントからは、他人の Context Radial に対してポインタクリック・ホバーによるアクション発火が起きないテストが緑
- [ ] 既存の Context Radial テスト群（Release-to-click・Grab 中の Save/Duplicate・Disabled ステータス・Miss クリア・Undo/Redo/Scale/New Entity/Inspector・Hand re-anchor）が、ローカルフォールバックモード・共有モード双方で緑
- [ ] ユーザー退出／セッション終了時に共有 Context Radial Slot が残留しないクリーンアップテストが緑
- [ ] `architecture/` を同一 PR で更新する: [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)（`EDIT_SCOPE_OWNER_SUB` の `ContextRadialRoot` 例外と `Privileged` 操作拒否／`Despawn` 許可）、[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（Context Radial の共有モード＋ローカルフォールバック）、[`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)（`acl.rs` / `listener.rs` の適用範囲）、[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)（`ContextRadialRoot`）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/shared-sim/src/scene_store/components/{catalog.rs,ui/}`
- `client/app/src/context_radial/`
- `client/app/src/surface/desktop/app_frame/context_radial.rs` · `client/app/src/surface/xr/core/frame/context_step.rs`
- `client/host-server/src/edit/{acl.rs,listener.rs,tests.rs}`
- [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-870](s-870-context-radial-local-uix-rebuild.md)
