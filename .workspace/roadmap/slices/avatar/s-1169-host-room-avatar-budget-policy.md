---
id: s-1169
slug: host-room-avatar-budget-policy
status: planned
area: [protocol, host, client, world, docs]
surface: [desktop, vr]
depends_on: [s-1149, s-1153, s-1155]
---

# s-1169 — ホスト単位のアバター予算ポリシー（ルーム設定・`SceneManifest` 配信・クライアント安全上限クランプ）

> 対応 Issue: [#1169](https://github.com/FRICK-ELDY/alchemy/issues/1169)  
> 親計画: [avatar-foundation-plan.md](../../memo/avatar-foundation-plan.md) · 参照: [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [10_client_app.md](../../../0_doc/architecture/current/10_client_app.md) · [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md)

**届ける結果（体感 1 文）:** ワールドを立てるホストが用途（大人数イベント向け〜少人数撮影向け）に応じたアバター予算ポリシーを設定・配信でき、参加クライアント全員の動作基準が揃うと同時に、各端末は自身の安全上限で自己防衛できる。

---

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| **3 層責務分離**: ① ホスト（ルームポリシー＝体験の基準）、② クライアント（ハード上限＋端末ローカル安全設定＝自己防衛・端末差吸収）、③ `assets-server`（保管・帯域上限 100 MiB）の境界を崩さず、クライアントの実効上限を `min(client_hard_cap, user_local_cap, host_room_policy)` で決定論的に算出する | `assets-server` の CAS 保存時にアバターの頂点数・ボーン数・モーフ数でアップロード自体を一律拒否すること（ワールド用途ごとの自由度を奪わないため、`assets-server` はファイルサイズ／軽量ヘッダ検証に留める） |
| **`SceneManifest` 経由の改ざん検知付き配信**: `protocol/proto/scene_manifest.proto` に `AvatarBudgetPolicy`（フィールド `10`、proto3 optional message）を追加し、`world_seal`（`ManifestSeal` JWT の `manifest_blake3`）の保護下で参加クライアントへ配信する。未設定またはフィールド `0` は現行標準値（`AssetDecodeBudget::standard()`）へフォールバックする | 30Hz `FrameDelta` ワイヤへ予算ポリシーを毎フレーム載せること（低頻度 `SceneManifest` のみで配信する） |
| **プリセット＋個別上書き**: ホスト起動・ルーム設定時にプリセット（`Lightweight` / `Standard` / `Rich`）または項目別上限（入力サイズ・展開サイズ・頂点数・インデックス数・総テクスチャ画素数・ジョイント数・モーフ数・骨格深さ）を指定でき、不正値・非有限・ハード上限超過は fail-closed でクランプまたは拒否する | GPU 固定配列上限（`MAX_AVATAR_JOINTS = 256`・`MAX_AVATAR_MORPH_TARGETS = 128`・`MAX_AVATAR_SKELETON_DEPTH = 64`）を超える値をホスト設定だけで動的拡張すること（GPU 側の拡張は別スライス） |
| **全アバター取得経路での一貫適用**: Desktop D&D 召喚（`avatar_import`）・装備アバター自動復元（`equipped_avatar`）・他ピア着用アバター取得の全経路が、入室中ルームの実効予算を参照する。超過時はどの予算項目を超過したかを安全に通知し、他ピア／復元失敗時はデフォルトアバターへ fail-safe フォールバックする | 端末ごとの動的 GPU 負荷計測によるリアルタイム自動 LOD スケールダウン・ユーザー別ホワイトリスト（将来のクライアント Safety UI スライスへ委譲） |
| **ライセンス・安全原則の維持**: `protocol/` は `Apache-2.0`、`host-server` / `client` / `world-server` は `MPL-2.0` を維持し、新規外部依存を追加しない | ホスト設定によるクライアント安全上限の緩和（ホストを無条件に信頼しない） |

---

## 設計境界・契約

### 1. 実効予算の算出式（fail-closed）

クライアントが入室中ルームでアバターをデコード・検証する際の実効上限は、すべての項目 $k$ について次式で求める：

$$\text{effective}[k] = \min\bigl(\text{CLIENT\_HARD\_CAP}[k],\ \text{local\_override}[k],\ \text{host\_policy}[k]\bigr)$$

- $\text{CLIENT\_HARD\_CAP}[k]$: クライアント側コンパイル時／実行時の絶対上限（GPU 固定配列・OOM 防衛線）。ホストや環境変数がこれより大きい値を指定しても必ずここへクランプする。
- $\text{local\_override}[k]$: クライアント端末側の環境変数（PR #1168 で導入済みの `ALCHEMY_ASSET_MAX_*` / `ALCHEMY_AVATAR_MAX_*`）および将来の端末 Safety 設定。未指定時は $\text{CLIENT\_HARD\_CAP}[k]$（ただし入力・頂点等の既定動作はホスト未指定時に `standard()`）。
- $\text{host\_policy}[k]$: 検証済み `SceneManifest.avatar_budget` の各フィールド。`0` またはメッセージ未設定時は「制限追加なし（クライアント既定 `standard()` に委ねる）」として扱う。
- ルーム退出・世代交代（`room_generation` 変化）時は、キャッシュ済みのホスト予算を即座に破棄し、別ワールドへ持ち越さない。

### 2. プリセット案（初期値・実装時に最終調整）

| 項目 | `Lightweight`（大人数イベント向け） | `Standard`（現行既定） | `Rich`（少人数・撮影向け） | クライアントハード上限 |
|:---|:---|:---|:---|:---|
| `max_input_bytes` | 16 MiB | 32 MiB | 64 MiB | 100 MiB |
| `max_expanded_bytes` | 64 MiB | 128 MiB | 256 MiB | 512 MiB |
| `max_vertices` | 100,000 | 500,000 | 1,000,000 | 2,000,000 |
| `max_indices` | 300,000 | 1,500,000 | 3,000,000 | 6,000,000 |
| `max_image_pixels` | 4,194,304 ($2048^2$) | 16,777,216 ($4096^2$) | 33,554,432 ($4096^2 \times 2$) | 67,108,864 ($8192^2$) |
| `max_avatar_joints` | 128 | 256 | 256 | 256（GPU 固定） |
| `max_avatar_morph_targets` | 64 | 128 | 128 | 128（GPU 固定） |
| `max_avatar_skeleton_depth` | 32 | 64 | 64 | 64（GPU 固定） |

### 3. ワイヤ契約（`protocol/proto/scene_manifest.proto`）

`SceneManifest` に以下を追加する（後方互換・未設定時は現行標準値；`ManifestSeal` の `manifest_blake3` 検証対象に自動包含）：

```protobuf
enum AvatarBudgetPreset {
  AVATAR_BUDGET_PRESET_UNSPECIFIED = 0;
  AVATAR_BUDGET_PRESET_STANDARD = 1;
  AVATAR_BUDGET_PRESET_LIGHTWEIGHT = 2;
  AVATAR_BUDGET_PRESET_RICH = 3;
}

message AvatarBudgetPolicy {
  AvatarBudgetPreset preset = 1;
  // 0 = use preset default; non-zero overrides the preset value (clamped by client hard cap).
  uint32 max_input_bytes = 2;
  uint32 max_expanded_bytes = 3;
  uint32 max_vertices = 4;
  uint32 max_indices = 5;
  uint32 max_image_pixels = 6;
  uint32 max_avatar_joints = 7;
  uint32 max_avatar_morph_targets = 8;
  uint32 max_avatar_skeleton_depth = 9;
}
```

### 4. ホスト設定・UI の段階的導入（Phase）

- **Phase 1（プロトコル＋`host-server`＋クライアント実効予算）**:
  - `protocol/proto/scene_manifest.proto` と `protocol/src/` に `AvatarBudgetPolicy`・プリセット解決・検証を追加。
  - `host-server` 起動設定（CLI / 環境変数・`HostSupervisor` 引き渡し）から `SceneManifest.avatar_budget` を設定し、`world-server` の `ManifestSeal` と整合させる。
  - クライアント `SharedState` にルーム実効 `AssetDecodeBudget` を保持し、`avatar_import/worker.rs`・`api/equipped_avatar.rs`・他ピアアバター読込経路で共通参照する。D&D 拒否時は「ルームポリシーにより超過した項目名と上限値」を明示する。
- **Phase 2（ホスト作成 UI / ワールド永続設定）**:
  - ホスト起動／ワールド作成 UI から `Lightweight` / `Standard` / `Rich`（および詳細設定）を選択できるようにし、`world-server` のワールド設定として保存・再起動後も維持する。
  - 他ピアのアバターがルーム予算・端末ローカル予算を超過した場合の視覚インジケータ（軽量フォールバック表示＋理由のインスペクタ表示）。

---

## 完了条件

- [ ] `protocol/proto/scene_manifest.proto` に `AvatarBudgetPolicy` / `AvatarBudgetPreset` が追加され、未設定・`0`・未知 enum 値・ハード上限超過値に対する決定論的解決・クランプの単体テストが緑
- [ ] `host-server` が起動設定（プリセット／個別上限）から `SceneManifest.avatar_budget` を構築・配信でき、`world-server` の `ManifestSeal` 検証を通過する統合テストが緑
- [ ] クライアントが `SceneManifest` 受信時に `effective = min(client_hard_cap, local_override, host_policy)` を算出し、D&D 召喚・装備自動復元・他ピアアバター取得の全経路で一貫適用されるテストが緑
- [ ] 悪意ある／過大な `AvatarBudgetPolicy` を含む `SceneManifest` に対して、クライアントが `CLIENT_HARD_CAP` を絶対に超えない（fail-closed）テストが緑
- [ ] ルーム退出・ワールド切替時に前ルームの `AvatarBudgetPolicy` が残留しない（世代フェンス／クリア）テストが緑
- [ ] 各変更ファイルが 500 行以下ルール（`check-pr-hygiene.sh`）を満たし、`cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` がすべて緑
- [ ] [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md)・[`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md)・[`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md)・[`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md) をコードと同一 PR で更新する

---

## 主変更境界

- `protocol/proto/scene_manifest.proto` · `protocol/src/`（`AvatarBudgetPolicy` 検証・プリセット解決）
- `client/host-server/src/main.rs` · `client/host-server/src/room_token/room_scene/` · `client/host-server/src/network_worker/`
- `client/app/src/asset_decode_budget/` · `client/app/src/scene/`（`SharedState` ルーム実効予算）· `client/app/src/avatar_import/worker.rs` · `client/app/src/api/equipped_avatar.rs` · `client/app/src/host_supervisor/`
- `world-server/lib/world/rooms/`（`ManifestSeal` / ワールド設定永続化）
- [`07_protocol.md`](../../../0_doc/architecture/current/07_protocol.md) · [`10_client_app.md`](../../../0_doc/architecture/current/10_client_app.md) · [`11_host_server.md`](../../../0_doc/architecture/current/11_host_server.md) · [`trust-boundary.md`](../../../0_doc/architecture/trust-boundary.md)

← [親計画](../../memo/avatar-foundation-plan.md)
