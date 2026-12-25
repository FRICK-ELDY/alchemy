---
id: s-1154
slug: avatar-trigger-radial-wear-and-acl
status: planned
area: [app, host, docs]
surface: [desktop, vr]
depends_on: [s-1148, s-1150, s-1151, s-1153]
---

# s-1154 — 召喚アバターのトリガー操作→「着る / キャンセル」ラジアルメニューと所有者限定着用フロー

> 対応 Issue: [#1154](https://github.com/FRICK-ELDY/alchemy/issues/1154)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [s-1148](s-1148-avatar-component-and-ownership-acl.md) · [s-888](../world-editing/s-888-context-radial-shared-scene-owner-only.md)

**届ける結果（体感 1 文）:** 目の前に召喚されたアバターへトリガー操作するとラジアルメニューに「着る / キャンセル」が表示され、所有者本人が「着る」を押すことで即座にそのアバターを着用でき、他人は一切着ることができない。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 召喚済み `AvatarRoot` エンティティへのトリガー操作（Desktop Primary クリック／トリガー、OpenXR 左右プライマリトリガー）を検出し、既存 `context_radial/`（UIX・本人限定共有パネル `s-888` 契約継承）で **アバター着用専用モード**（「着る / Wear」および「キャンセル / Cancel」の 2 セクター）を開く | アバターの Drive 保存・アカウント永続復元（次スライス [s-1155](s-1155-avatar-drive-save-and-equipped-persistence.md) 担当） |
| **着る権利（所有権）の厳格強制**: `AvatarRoot.AVATAR_OWNER_SUB == local_sub` の場合のみ「着る」を有効化・実行可能とし、非所有者がトリガーした場合は「着る」を無効表示（権利なしの理由をステータス表示）するうえ、改ざんクライアントが直接 `EditProposal` を送信しても `host-server`（[s-1148](s-1148-avatar-component-and-ownership-acl.md) ACL）が fail-closed 拒否する | 他人への一時試着許可・アバター共有コピー・マーケット課金連携（`market-server` BSL 境界） |
| 「着る」確定時、署名付き `EditProposal` で自 `user_root` の `AvatarWearer` 参照を当該アバターへ更新し、確定 `EditCommit` 受信で自クライアントおよびルーム内他ピアのアバター表示・IK（[s-1151](s-1151-humanoid-ik-contract-and-solver.md)）・スキニング（[s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md)）・揺れ物（`s-1111`）を即座に切り替え、召喚プレビューエンティティを整理（Undo 履歴非汚染）する | 着用前の全身プレビューミラーや複数アバター同時重ね着 |
| 「キャンセル」選択・メニュー外リリース・対象アバターの途中消滅・退室／hotswitch yield 時は、着用状態を一切変更せず安全にメニューを閉じる | 通常 Context Radial（Undo / Redo / Inspector / Scale / Common Tools）の既存操作契約の変更 |

---

## 設計境界・契約

- **入力調停（Desktop / XR 共通）**:
  - 既存の優先順位（Dash 開 ＞ モーダル ＞ テキスト入力/IME ＞ Grab 保持中 ＞ Common Tool 操作 ＞ ワールドトリガー）を壊さず、ツール未装備かつ Grab 非保持状態で `AvatarRoot` をヒットしたトリガーのみアバター着用ラジアルを起動する。
  - 通常 Grab（RMB / XR Grip）でのアバター位置調整や、Grab 中の Context Radial「Save（Drive 保存）」と干渉しない操作分離を維持する。
- **ラベルと多言語・Tier-1 フォント契約**:
  - `context_radial/` の表示ラベル契約（Tier-1 ASCII / Tier-2 CJK 対応範囲）と整合させ、Desktop / XR 双方で「着る（Wear）」と「キャンセル（Cancel）」および非所有者時の無効状態が視認できること。
- **着用完了後の後始末**:
  - 「着る」が `host-server` に受理（`EditCommit(accepted=true)`）されたことを確認してから召喚プレビュー `AvatarRoot` エンティティを `Despawn` する（失敗・拒否時は召喚エンティティを消さず、元のアバターを維持する fail-closed 設計）。

---

## 完了条件

- [ ] `client/app/src/context_radial/`（`items.rs` / `state.rs` / `uix.rs`）にアバター着用専用モード（「着る / Wear」「キャンセル / Cancel」、対象 `AvatarRoot` エンティティ束縛、所有者チェック）が追加されている
- [ ] Desktop（`surface/desktop/`）および OpenXR（`surface/xr/core/frame/`）双方で、召喚アバターへのトリガー→ラジアル表示→「着る」着用切替→召喚プレビュー整理、および「キャンセル」無副作用終了のテストが緑
- [ ] 権限否定系テスト：① 他ユーザー召喚アバター（`AVATAR_OWNER_SUB != local_sub`）では UI で「着る」が無効 ② 直接 `EditProposal` を発行しても `host-server` が拒否 ③ 対象エンティティが途中消滅してもクラッシュ・誤着用しない ④ 着用拒否時に元アバターと召喚エンティティが維持される ことがすべて緑
- [ ] 既存の Context Radial（Undo / Redo / Inspector / Scale / DevTool / FluxTool）および Grab / Save の回帰テストがすべて緑
- [ ] 各変更ファイル 500 行以下・`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/app/src/context_radial/`（着用モード・アイテム構成・ルーティング・テスト）
- `client/app/src/surface/desktop/` · `client/app/src/surface/xr/core/frame/`（トリガー検出・着用確定ハンドラ）
- `client/host-server/src/edit/`（着用切替とプレビュー整理の結合テスト）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md) · [次: s-1155](s-1155-avatar-drive-save-and-equipped-persistence.md)
