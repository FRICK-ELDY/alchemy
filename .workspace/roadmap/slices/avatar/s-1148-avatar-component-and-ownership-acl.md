---
id: s-1148
slug: avatar-component-and-ownership-acl
status: planned
area: [protocol, shared-sim, host, world, docs]
surface: [desktop, vr]
depends_on: [s-1104, s-1111]
---

# s-1148 — アバター構成コンポーネント（`AvatarRoot` 等）と所有者限定着用権 ACL・着用参照同期契約

> 対応 Issue: [#1148](https://github.com/FRICK-ELDY/alchemy/issues/1148)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [scene_store_sim_arena.md](../../scene_store_sim_arena.md) §4.3 · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** 空間上に召喚されたアバターの所有者と着用対象がプロトコル・`SceneStore`・`host-server` ACL の一貫した契約で保護され、召喚した所有者本人以外は改ざんクライアントを用いても着用できない土台が整う。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `protocol/src/edit_field*` および `client/shared-sim/src/scene_store/components/` にアバター構成コンポーネント群（`AvatarRoot`: `k = 46` / 帯域 `4600..=4699`、`AvatarWearer`: `k = 47` / 帯域 `4700..=4799`）を登録し、`PROTOCOL_PIN` 非バンプ・未割当オフセット fail-closed 拒否・未知 discriminant fail-closed 拒否をコンパイル時および単体テストで固定する | GPU スキニング描画・BlendShape モーフ描画・Humanoid IK 計算（[s-1150](s-1150-gpu-skinned-mesh-and-blendshape-render.md) / [s-1151](s-1151-humanoid-ik-contract-and-solver.md) 担当） |
| `AvatarRoot` に `AVATAR_ASSET_URI`（`alch://` fail-closed 検証、`World.AssetUri` / `PlaceHashes` と同一契約）・`AVATAR_OWNER_SUB`（召喚者＝所有者 `sub`、最大長・制御文字・UTF-8 検証）・`AVATAR_EYE_HEIGHT_M`（有限値クランプ）・`AVATAR_SCHEMA_VERSION`（`1..=1`）を定義し、`AvatarWearer`（`user_root` 側へ付与）に `AVATAR_WEARER_ASSET_URI` / `AVATAR_WEARER_SOURCE_NODE` を定義する | 30Hz `FrameDelta` ワイヤや `SceneStore` スロットへ Humanoid 55 ボーン配列や二次ボーン（100〜150 本）を載せること（§4.3 に従いクライアントローカル専任を維持） |
| `host-server` の編集 ACL（`client/host-server/src/edit/acl/`）に **所有者限定着用権ゲート** を実装し、`AvatarRoot` の `AVATAR_OWNER_SUB` 書換を非 `Privileged` に対して拒否、`SpawnPrefab` で `AvatarRoot` を含む場合は `AVATAR_OWNER_SUB == editor_sub` を必須化（他人 `sub` の詐称召喚を fail-closed 拒否）、さらに `AvatarWearer` の書換は **当該 `user_root` の本人（`Presence` 帰属 `sub == actor_sub`）かつ対象 `AvatarRoot` の `AVATAR_OWNER_SUB == actor_sub`（または本人所有の既出／`SpawnTicket` 確認済みアバター `blake3`）** のみ許可する | Desktop D&D インポート UI・Context Radial「着る / キャンセル」UX・`assets-server` アカウント永続化（[s-1153](s-1153-desktop-dnd-avatar-summon-and-upload.md)〜[s-1155](s-1155-avatar-drive-save-and-equipped-persistence.md) 担当） |
| `AvatarRoot` / `AvatarWearer` の `alch://` URI 参照を既存の所有権ロンダリング検疫（`scene_contains_blob_blake3`・`SpawnTicket` 照合・`World.PlaceHashes.from_scene/1` 連携）へ対称接続し、他人アバター `blake3` の無断混入を fail-closed 拒否する | 複数ユーザー間でのアバター試着許可・レンタル共有・`market-server` 課金 License Token 検証（BSL 境界） |
| `protocol/` は `Apache-2.0`、`shared-sim` / `host-server` / `world-server` は `MPL-2.0` を維持し、新規外部依存クレートを追加しない | 既存 `ComponentKind`（`1..=45`）や凍結フィールド帯域（`1..=99`）の破壊的変更 |

---

## 設計境界・契約

- **コンポーネント番号帯（現行末尾 `ContentSizeFitter = 45` の直後）**:
  - `AvatarRoot = 46`（`ComponentRole::Avatar` または専用ロール、帯域 `4600..=4699`）: 空間に召喚・保存・着用対象となるアバタープレハブのルートマーカー兼メタデータ。`arena_summary_bit = None`（物理・描画サマリを膨張させない）。
  - `AvatarWearer = 47`（帯域 `4700..=4799`）: ルーム内の `user_root`（`Presence` 帰属エンティティ）に紐づく現在着用中のアバター参照。`SceneSnapshot` / `EditCommit` 経由で全参加者へ軽量同期し、各クライアントがローカルでデコード・IK・スキニング描画する。
- **所有権・着用権の二重防御（fail-closed）**:
  1. `AvatarRoot` 召喚時: `SpawnPrefab` に `AvatarRoot` が含まれる場合、`AVATAR_OWNER_SUB` が `editor_sub` と一致しない提案は `host-server` が `AUTH` で拒否する（`s-888` `ContextRadialRoot` の `EDIT_SCOPE_OWNER_SUB` 検証と同型）。
  2. 着用更新時: `AvatarWearer` の `SetField` / `AttachComponent` は、対象エンティティが要求元 `actor_sub` の `user_root` であること、かつ参照する `AvatarRoot` の `AVATAR_OWNER_SUB == actor_sub`（または本人検証済み `SpawnTicket` 由来 `blake3`）であることを `host-server` が検証する。他人の `user_root` への強制着せ替えや、他人の召喚アバターの無断着用はすべて `AUTH` で拒否する。
  3. Room Save 保護: `AvatarWearer` はセッション内 `user_root` 所属の揮発着用状態として Room Save 対象外とし、`AvatarRoot` 単体の空間配置（または Drive `put_back`）と明確に分離する。

---

## 完了条件

- [ ] `protocol/src/edit_field*` に `AvatarRoot`（`4600..`）および `AvatarWearer`（`4700..`）のフィールド定数・値域検証・コンパイル時バンド検証（`band_checks`）が追加され、未割当オフセット・非有限値・不正 URI・過長 `sub` が fail-closed 拒否されるテストが緑
- [ ] `client/shared-sim/src/scene_store/components/` に `AvatarRoot` / `AvatarWearer` が登録され、`ComponentKind::from_u16` 往復・`duplicate/remap.rs` 整合・`scene_contains_blob_blake3` 抽出・値型ビュー（`Copy`・ゼロアロケーション）の単体テストが緑
- [ ] `client/host-server/src/edit/acl/` に所有者限定着用権 ACL（① 他人 `sub` での `AvatarRoot` 召喚拒否 ② 非所有者による他者召喚アバターの着用拒否 ③ 他者の `user_root` 着用書換拒否 ④ 未認証・`view-only` 拒否 ⑤ 所有者本人の正常着用受理）のテストが緑
- [ ] `world-server` の `World.PlaceHashes.from_scene/1` および Save 検証（揮発 `AvatarWearer` 除外・`AvatarRoot` URI 検疫）の Elixir テストが緑
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` / `mix format` / `mix test` がすべて緑
- [ ] [`06_world_server.md`](../../../0_doc/architecture/current/06_world_server.md)・[`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)・[`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)・[`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) をコードと同一 PR で更新する

---

## 主変更境界

- `protocol/src/edit_field*` · `protocol/src/edit_field_ids/`
- `client/shared-sim/src/scene_store/components/` · `client/shared-sim/src/scene_store/duplicate/remap.rs`
- `client/host-server/src/edit/acl/` · `client/host-server/src/edit/save/`
- `world-server/lib/world/rooms/scene/` · `world-server/lib/world/place_hashes.ex` · `world-server/lib/world/asset_uri.ex`（`alch://` URI 抽出本体）
- [`06_world_server.md`](../../../0_doc/architecture/current/06_world_server.md) · [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`12_shared_sim.md`](../../../0_doc/architecture/current/12_shared_sim.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [親計画](../../memo/avatar-foundation-plan.md) · [次: s-1149](s-1149-vrm-glb-humanoid-skin-decoder.md)
