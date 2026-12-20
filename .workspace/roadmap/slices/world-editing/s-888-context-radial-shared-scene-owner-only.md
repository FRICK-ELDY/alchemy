---
id: s-888
slug: context-radial-shared-scene-owner-only
status: planned
area: [client, host, docs]
surface: [desktop, vr]
depends_on: [s-870]
---

# s-888 — Context Radial の共有 SceneStore 化（他者可視化・個人のみ操作可）

> 対応 Issue: [#888](https://github.com/FRICK-ELDY/alchemy/issues/888)

**届ける結果（体感 1 文）:** ルーム内で Context Radial を開くと他のユーザーからもメニューの開閉・位置・選択状態が見えるようになりつつ、ボタンを押したり閉じたりできるのは開いた本人のみに限定される。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 6）

---

## 前提（未決：人の承認が必要）

現行 `client/host-server/src/edit/acl.rs` は次の 2 点を定めている。本スライスの「個人のみ操作可」はこの仕様の変更を伴うため、**着手前に以下を承認で決める**。認可ルールの変更は実装者の判断で行わない（[`guardrails.mdc`](../../../../.cursor/rules/guardrails.mdc) の「人に回す」対象）。

1. **非特権ユーザーによる `EDIT_SCOPE_OWNER_SUB` の付与**: 現行は、非特権 Co-Editor に対して `SetField`（`component_id == 0` かつ当該 `field_id`）と `SpawnPrefab` 内の当該キー指定を無条件に拒否している。自分の Context Radial に `EDIT_SCOPE_OWNER_SUB = <local_sub>` を付けて生成するには、この拒否の範囲を「自分が生成したルート Slot に限り許可」等へ緩める必要がある。
2. **Host / world owner の例外**: `subtree_acl_allows` は `is_host_or_owner = true` で全スコープを上書きする。承認内容が「Host も含め個人のみ」なら例外の削除、「Host は管理者として例外を維持」なら現行どおりとし、その旨を完了条件に記録する。

前提 1・2 が承認されるまで、本スライスは `planned` のまま着手しない。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ルーム接続時、Context Radial を共有 `SceneStore` 上の UIX ツリー（`Canvas` + `ArcLayout` + `OutlinedArc` + `Button` + `Text`）として構築し、他ユーザーからも視認できるようにする | 他ユーザーによるボタン押下・開閉・掴み操作（非許可） |
| 承認された前提 1 の範囲で、ルート Slot に開いた本人の `sub` を `EDIT_SCOPE_OWNER_SUB` として設定し、クライアント側ポインタ判定（非所有者は無効化）と host-server ACL（S22）の二段で、所有者以外の操作を fail-closed に拒否する | 承認されていない例外（前提 2）。承認内容に従い、未承認の間は現行仕様（Host / world owner は操作可能）のまま |
| 退出・切断時に当該ユーザーの共有 Context Radial Slot を片付け、ゴーストメニューを残さない | 認証・署名検証・SoftLease・検疫の緩和 |
| 未接続・ログイン前・オフライン時は [s-870](s-870-context-radial-local-uix-rebuild.md) のローカル専用 `SceneStore` 経路へフォールバックし、既存機能パリティ（Release-to-click・XR 磁気吸着・Leave-pad 自動クローズ・全アクション）を維持する | サブメニュー階層の追加や新規メニュー項目の増設 |

## 完了条件

- [ ] 前提 1・2 の承認内容が本文または PR 本文に記録され、それに対応する `acl.rs` 変更と既存 ACL テスト（`client/host-server/src/edit/tests.rs` の S22 系）の更新が同一 PR に含まれている
- [ ] ルーム接続状態で Context Radial を開くと、共有 `SceneStore` 上に `EDIT_SCOPE_OWNER_SUB = <local_sub>` を持つ UIX ツリーが生成・表示され、他クライアントでも同じ位置・状態で描画される
- [ ] 非所有者（別の `sub`）のクライアントからは、他人の Context Radial に対してポインタクリック・ホバーによるアクション発火が起きず、`host-server` へ直接編集 Op を送っても `EDIT_SCOPE_OWNER_SUB` ACL で fail-closed 拒否されるテストが緑
- [ ] 既存の Context Radial テスト群（Release-to-click・Grab 中の Save/Duplicate・Disabled ステータス・Miss クリア・Undo/Redo/Scale/New Entity/Inspector・Hand re-anchor）が、ローカルフォールバックモード・共有モード双方で緑
- [ ] ユーザー退出／セッション終了時に共有 Context Radial Slot が残留しないクリーンアップテストが緑
- [ ] `architecture/current` を同一 PR で更新する: [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)（Context Radial の共有モード＋ローカルフォールバック）、[`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)（`EDIT_SCOPE_OWNER_SUB` の付与条件と例外）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `client/app/src/context_radial/`
- `client/app/src/surface/desktop/app_frame/context_radial.rs` · `client/app/src/surface/xr/core/frame/context_step.rs`
- `client/host-server/src/edit/acl.rs`（前提 1・2 の承認内容に限る）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-870](s-870-context-radial-local-uix-rebuild.md)
