# 足場固め・並走負債引退・既知小穴回収計画（s-1119〜s-1125）

**位置づけ:** 現行アーキテクチャに残っている並走 UI 系統（`system_ui/AdaptedLayout`）、物理・実行面負債（AVBD SAP / エッジ接触 / CCD、`EpochSheet` / `sim_pages` 二重化）、スケルトン留まりの `ids::WireToLocal`、および既知の小穴（`auth-server` `/friends/check` レート制限抜け、`zoning.proto` 未接続）を計画的に回収・引退させる 7 本の縦スライス計画。  
**前提:** [alchemy-uix-plan.md](alchemy-uix-plan.md) §8（目標レビュー期日 `2027-06-30`）、[scene_store_sim_arena.md](../scene_store_sim_arena.md) §9（目標レビュー期日 `2027-03-31`）、および [s-1091](../slices/world-editing/s-1091-bvh2-cacheline-and-watertight-raycast.md)（BVH2 広域判定）が定義済み。

## 1. 背景と回収対象

| 領域 | 現状（現行コード） | 回収・引退の狙い |
|:---|:---|:---|
| UI 並走（`system_ui` vs `world_ui`） | `world_ui` UIX Phase A は稼働済みだが、Dash 本体は `AdaptedLayout` 並走系統が残存 | UIX Phase B ウィジェット整備 → 全 Dash タブ移行 → `system_ui/` 配下の `AdaptedLayout` 並走系統を引退（2 スライス分割；Dash 外ツール共有描画は隔離維持） |
| 剛体物理（AVBD） | `rigid_solver/avbd/` は SAP 広域判定・面接触中心・CCD 未実装で、大規模密集・角衝突・高速体で制約あり | `s-1091` BVH2 統合・エッジ-エッジ接触・高速体 CCD で Rapier 実験依存なしの剛体本線品質へ |
| 実行面二重化（`EpochSheet` / `sim_pages`） | `sync_dirty_sheet_to_arena_work` と `shared-sim/src/sim_pages/` が約 30 ファイルに跨がり残存 | `scene_store_sim_arena.md` §9.2 の 4 条件を満たし、`SimArena` 出版一本化＋`sim_pages` 削除を完遂 |
| 3 層 ID（`ids::WireToLocal`） | `ids/mod.rs` は S26 で 3-tier storage（密 `Vec` + `0x1000_0000` 帯 256 件 + `HashMap`）へ改修済みだが、総エントリ数上限・古い module doc 同期・`host-server` 本番結線が未完 | `WireToLocal` の総エントリ上限（cap）追加・古い doc 同期の上で、`host-server` の `SimPatch` / 30Hz ワイヤ変換へ安全に本番結線 |
| `auth-server` `/friends/check` | `router.ex` で `:social_mutate` 枯渇回避のためレート制限パイプライン外に置かれている | 変更系とは独立した専用読取バケット（`social_read_ip` / `social_read_user`）を追加し列挙乱用を抑止 |
| `protocol/proto/zoning.proto` | `AgeTier` / `ContentRating` enum が定義済みだがピア間ワイヤ未接続のまま残存 | ピア間ワイヤ搭載要否を未成年保護・プライバシー観点で確定し、採用または HTTP 専任整理へ一本化 |

## 2. スライス一覧と依存関係

| 順 | スライス | 主担当領域 | 依存 | 引退対象（`retires`） |
|:---|:---|:---|:---|:---|
| 1 | [s-1119](../slices/dash-ui/s-1119-world-ui-phase-b-widgets-and-first-tabs.md) | `dash-ui` | — | —（`s-1120` の前段） |
| 2 | [s-1120](../slices/dash-ui/s-1120-retire-system-ui-adapted-layout.md) | `dash-ui` | `s-1119` | `system_ui/AdaptedLayout` |
| 3 | [s-1121](../slices/world-editing/s-1121-avbd-bvh2-broadphase-edge-contact-ccd.md) | `world-editing` | `s-1091` | — |
| 4 | [s-1122](../slices/code-hygiene/s-1122-retire-sim-pages-and-epoch-sheet-ring3.md) | `code-hygiene` | — | `shared-sim/sim_pages`, `host-server/sync_dirty_sheet_to_arena_work` |
| 5 | [s-1123](../slices/wire-protocol/s-1123-wire-to-local-high-id-and-live-wiring.md) | `wire-protocol` | — | — |
| 6 | [s-1124](../slices/code-hygiene/s-1124-auth-friends-check-read-ratelimit.md) | `code-hygiene` | — | — |
| 7 | [s-1125](../slices/wire-protocol/s-1125-zoning-proto-wire-decision.md) | `wire-protocol` | — | — |

`s-1119 → s-1120` および `s-1091 → s-1121` の 2 本の順序関係を除き、すべて独立して並列着手可能。進捗の正本は各スライス文書の `status` とする。

## 3. 引退・保守の原則

- **引退条件と期日の明文化**:
  - `system_ui/AdaptedLayout`（`s-1120`）: [alchemy-uix-plan.md](alchemy-uix-plan.md) §8 の全タブ移行・テスト緑を条件とし、目標レビュー期日は **`2027-06-30`**。
  - `shared-sim/sim_pages`・`sync_dirty_sheet_to_arena_work`（`s-1122`）: [scene_store_sim_arena.md](../scene_store_sim_arena.md) §9.2 の 4 条件（Ring3 Arena Published 化・Work 直接書込・先祖返り／TELEPORT 否定系緑・`holder_slot` 単一権威）を条件とし、目標レビュー期日は **`2027-03-31`**。なお旧採番 `x0117`〜`x0119` は移行枠として閉じているが実コードの削除が未了のため、`s-1122` を現行の実装・削除正本スライスとして扱う。
- **ライセンス・品質ゲート・依存**:
  - `protocol/` は Tier ①（`Apache-2.0`）、`auth-server/`・`client/` は Tier ②（`MPL-2.0`）を維持。
  - テスト削除や lint / deny 緩和で緑にしない。新規外部依存パッケージの無断追加をしない。`client/shared-sim` は `#![forbid(unsafe_code)]`・決定論・定常ゼロアロケーションを維持する。
- **補足（`architecture/current/` のテーブル保守）**: `current/` 側で肥大しがちな一覧表の圧縮は単独スライス化せず、各機能スライスが対象章を更新するタイミングで併せて整理する。

## 4. 参照

- [Alchemy UIX 計画](alchemy-uix-plan.md) §8
- [品質本線: Scene Store × Sim Arena](../scene_store_sim_arena.md) §9
- [s-1091: BVH2 キャッシュライン整列＋Watertight レイ交差](../slices/world-editing/s-1091-bvh2-cacheline-and-watertight-raycast.md)
- [現行コード地図: protocol](../../0_doc/architecture/current/07_protocol.md) · [auth-server](../../0_doc/architecture/current/04_auth_server.md) · [host-server](../../0_doc/architecture/current/11_host_server.md) · [shared-sim](../../0_doc/architecture/current/12_shared_sim.md) · [client/app](../../0_doc/architecture/current/10_client_app.md)
- [信頼境界](../../0_doc/architecture/trust-boundary.md) · [音声通話・未成年保護](../Protection_of_Minors_in_Calling_Services.md)
