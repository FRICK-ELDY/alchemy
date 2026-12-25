---
id: s-1153
slug: desktop-dnd-avatar-summon-and-upload
status: planned
area: [app, docs]
surface: [desktop]
depends_on: [s-1148, s-1149, s-1101, s-1102]
---

# s-1153 — Desktop 画面へのファイル D&D（`glb` / `gltf` / `vrm`）→ アバター構成判定・assets 登録・目の前召喚

> 対応 Issue: [#1153](https://github.com/FRICK-ELDY/alchemy/issues/1153)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [s-1148](s-1148-avatar-component-and-ownership-acl.md) · [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) · [s-1101](../onboarding/s-1101-assets-pre-connect-operator-verification.md)

**届ける結果（体感 1 文）:** Desktop の Alchemy 画面に `.vrm` / `.glb` / `.gltf` ファイルをドラッグ＆ドロップするだけでアバター構成が自動判定され、`assets-server` へ安全に登録されたうえで、自分の目の前へアバターが召喚される。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `client/app/src/surface/desktop/winit_handler/` で `WindowEvent::HoveredFile` / `HoveredFileCancelled` / `DroppedFile` を受け取り、拡張子（`.vrm` / `.glb` / `.gltf`）・ファイル実サイズ・マジックバイト・シンボリックリンク／パストラバーサル（`.gltf` の外部 `.bin` / テクスチャ相対参照を含む）を `AssetDecodeBudget` で fail-closed 検疫する | `.fbx` / `.blend` の展開（[s-1157](s-1157-dnd-fbx-native-and-blend-bridge.md) 担当）およびトリガーからの着用ラジアルメニュー（[s-1154](s-1154-avatar-trigger-radial-wear-and-acl.md) 担当） |
| 検疫通過ファイルをバックグラウンドワーカー（描画・UI スレッド非ブロック）で [s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md) デコーダへ通し、アバター構成（Humanoid 骨格＋SkinnedMesh）なら **アバター召喚パス** へ、非アバター 3D モデルなら **通常 `StaticMesh` 召喚または明示案内** へ決定論的に分岐する | 未入室（「錬成の庭」・認証前）・`view-only`・`AssetsOperatorGate` 停止中での共有ルーム無断配置 |
| アバター構成の場合、`AssetsOperatorGate`（`s-1101`）と認証状態を確認したうえで、`assets-server` へ正規化アバター blob（＋必要に応じ `Texture2D` blob）を `POST /api/v1/blobs` 登録し、`POST /api/v1/spawn_tickets` を取得して、カメラ視線前方（床接地・自分向き）へ `AvatarRoot`（`AVATAR_OWNER_SUB = local_sub`）＋`ObjectRoot`＋`BoxCollider`＋`Grabbable`＋マテリアル構成を原子 `EditSpawnPrefab` で召喚する | D&D 時点での自動着用（必ず目の前に召喚→明示トリガーで「着る」確認の UX を守る）および自動 Drive 保存（Drive 保存は [s-1155](s-1155-avatar-drive-save-and-equipped-persistence.md) 担当） |
| 進行状況・成功・拒否理由（サイズ超過・アバター非構成の不足ボーン・Quota 超過・権限不足・未入室）を既存の HUD トースト（`hud_toast.rs`）へ表示し、ログアウト・退室・接続切替・終了時は世代フェンス（`(auth_work_epoch, room_generation, assets_gate_gen)`）で遅着アップロード／召喚結果をすべて破棄し、JWT やローカルフルパス等の秘密・機微情報をログや共有シーンへ出さない | 複数ファイルの同時一括大量ドロップ並列アップロード（安全のため同時処理数 1・処理中ドロップは明確にビジー案内して拒否） |

---

## 設計境界・契約

- **入力サニタイズと `.gltf` パッキング**:
  - `.gltf`（JSON + 外部 `.bin` + 外部画像）がドロップされた場合、同一ディレクトリ配下の正規化相対パスのみを `AssetDecodeBudget` 総容量上限内で読み取り、単一自己完結 GLB バイナリへ正規化してから BLAKE3 計算・`assets-server` 登録を行う（外部 URL・親ディレクトリ参照 `..`・シンボリックリンク逸脱は即拒否）。
  - `.vrm` / `.glb` はそのまま単一バイナリとして検疫・BLAKE3 計算・登録する。
- **目の前召喚ポーズ計算**:
  - カメラ位置＋視線水平方向前方 `1.5 m`（壁・床の有限値クランプ付き）へ配置し、アバター正面が召喚ユーザー側を向く回転（`yaw`）を設定する。
  - `AVATAR_OWNER_SUB` には現在の認証済み `local_sub` を刻印し、召喚直後から所有者本人だけが着用権を持つ状態を確立する（[s-1148](s-1148-avatar-component-and-ownership-acl.md) ACL と連動）。

---

## 完了条件

- [ ] `client/app/src/surface/desktop/winit_handler/` に `HoveredFile` / `HoveredFileCancelled` / `DroppedFile` ハンドリングとドロップインジケータ／トースト通知が結線されている
- [ ] `client/app/src/avatar_import/`（新設・二層分割・各 500 行以下）にファイル検疫・`.gltf` 自己完結 GLB 化・アバター構成自動判定・非同期 `assets-server` アップロード＋`SpawnTicket` 取得・視線前方 `AvatarRoot` 召喚（`EditSpawnPrefab`）が実装されている
- [ ] 単体・結合テストで ① `.vrm` / `.glb` / `.gltf` アバターの正常召喚（`AVATAR_OWNER_SUB == local_sub`） ② 非アバター GLB の誤召喚防止 ③ サイズ超過・破損・パストラバーサル `.gltf`・`AssetsOperatorGate` 停止中・未入室・退室後遅着の fail-closed 拒否 ④ JWT・秘密情報の非露出を固定している
- [ ] `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test -p client` が緑
- [ ] [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) をコードと同一 PR で更新する

---

## 主変更境界

- `client/app/src/avatar_import/`（新設: 検疫・`.gltf` パッキング・非同期アップロード＆召喚ワーカー・テスト）
- `client/app/src/surface/desktop/winit_handler/` · `client/app/src/surface/desktop/inventory_flow/`
- `client/app/src/inventory/`（`POST /api/v1/blobs` / `spawn_tickets` 連携）
- [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [前: s-1152](s-1152-avatar-lip-sync-and-expression-runtime.md) · [次: s-1154](s-1154-avatar-trigger-radial-wear-and-acl.md)
