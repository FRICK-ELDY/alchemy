---
id: s-887
slug: shared-inspector-multi-user-and-permission-gate
status: planned
area: [protocol, client, host, docs]
surface: [desktop, vr]
depends_on: [s-886]
---

# s-887 — 共有インスペクターの複数枚・他者操作とルーム権限ゲート接続点

> 対応 Issue: [#887](https://github.com/FRICK-ELDY/alchemy/issues/887)

**届ける結果（体感 1 文）:** 複数の共有インスペクターを同時に開いて他ユーザーと一緒に操作でき、かつルーム権限に応じて「操作できる人／見るだけの人」を一貫した境界で安全に制御できる土台が整う。

根拠: [grabbable-inspector-and-shared-ui-plan.md](../../memo/grabbable-inspector-and-shared-ui-plan.md)（Slice 5）

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| ルーム内に存在する複数の `SceneInspector` Slot を同時描画・個別ヒット・個別操作でき、`SelectedEntity` / `RootEntity` の変更が全クライアントへ同期される | ルーム権限システム本体（ロール管理 UI・Room Token への新規権限クレーム発行・動的ロール変更プロトコル） |
| ホバー・スクラブ中ドラフト・検索文字列・テキスト編集中バッファ等の揮発状態はクライアントローカルかつインスペクター Slot 単位に分離し、他者の視界や入力を壊さない | 同一フィールドの同時編集合意（既存 SoftLease / CAS 契約に従い、競合時は安全にリジェクト） |
| インスペクター操作可否を判定する単一の権限ゲート境界（クライアント UI 側の `can_operate_inspector`＋`host-server` 側の fail-closed 編集 ACL チェック）を分離し、権限のないユーザーには閲覧専用として操作を無効化・サーバー側でも拒否する | 認証・署名検証・SoftLease・検疫の緩和（fail-open は一切行わない） |

## 完了条件

- [ ] 2 枚以上の `SceneInspector` Slot を同時に開いた状態で、それぞれ独立した `RootEntity` / `SelectedEntity` を持ち、片方の操作がもう片方の選択やスクラブ状態を壊さないユニットテストが緑
- [ ] 他クライアントが `SceneInspector` の `SelectedEntity` を変更したとき、ローカル側の描画内容（選択行・プロパティ表示）が即座に同期反映されるテストが緑
- [ ] 権限ゲート関数（`protocol/src/sim_capability.rs` の能力ビット、または同等の判定境界）が定義され、同モジュールの保証・非保証コメントを更新し、既存の `guest` / `host` への既定割り当てが変わらないことを既存テストで固定し、権限なしセッションに対してクライアント側はインスペクター上の操作入力を無効化（閲覧のみ）、`host-server` 側は `SceneInspector` 関連を含む編集 Op を fail-closed で拒否するテストが緑
- [ ] 将来のルーム権限システム導入時に、権限ゲートの判定差し替えのみでインスペクター操作可否と実編集可否が連動する構造になっている（呼び出し側にロール文字列ハードコードを散らさない）
- [ ] `architecture/current` を同一 PR で更新する: [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)（共有インスペクターと権限ゲート境界）
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `clippy -D warnings` / 全関連テストが通る

## 主変更境界

- `protocol/src/sim_capability.rs`
- `client/app/src/spatial_lens/`
- `client/host-server/src/edit/acl.rs`
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)

← [設計計画書](../../memo/grabbable-inspector-and-shared-ui-plan.md) · [s-886](s-886-scene-inspector-shared-slot.md) · [s-888](s-888-context-radial-shared-scene-owner-only.md)
