---
id: s-1123
slug: wire-to-local-high-id-and-live-wiring
status: planned
area: [shared-sim, host-server]
---

# s-1123 — `ids::WireToLocal` の総エントリ上限化・doc 同期と `host-server` 本番配線

> 対応 Issue: [#1123](https://github.com/FRICK-ELDY/alchemy/issues/1123)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) · [x00e4](../x00e4-three-layer-ids.md)

**届ける結果（体感 1 文）:** 3-tier 実装済みの `ids::WireToLocal` に明示的な総エントリ上限（cap）を設けた上で `host-server` の `SimPatch` / 30Hz ワイヤ変換へ本番結線し、高 ID 帯（`0x1000_0000` 等）や悪意ある大量 ID 注入でも OOM せず安全に動作する。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| S26 で 3-tier storage（密 `Vec` 65,536 + `0x1000_0000` ユーザーノード帯 256 件 + `HashMap` オーバーフロー）へ改修済みの `client/shared-sim/src/ids/` について、総エントリ数上限（`max_entries` cap、既定 Arena 上限連動）を構造的に強制し、無制限 `HashMap` 挿入によるメモリ枯渇を遮断するとともに古い module doc コメント（~1 GiB 警告）を実実装へ同期する | `PROTOCOL_PIN` や `EditProposal.entity_id: u32` の破壊的書き換え、および `Save` / VCS 全体の `StableUuid` 完全移行 |
| `host-server` の `SimPatch` リマップおよび 30Hz フレーム変換経路を `WireToLocal` へ本番結線し、予約 ID（`SLOT_ABSENT`・`TRASH_ENTITY_ID`）・総エントリ上限超過 ID・正逆不整合を fail-closed 拒否する | 異なるホスト間の `WireSlotId` 永続化や、freelist 圧縮による既存セッション途中での ID 付け替え |
| `#![forbid(unsafe_code)]`・定常ホットパス（密帯／ユーザーノード帯）でのゼロアロケーション・新規外部クレート非追加を維持する | クライアント描画側 `EntityId` API の全面刷新 |

## 完了条件

1. `client/shared-sim/src/ids/mod.rs` の `WireToLocal` に明示的な総エントリ数上限（`with_max_entries` / 既定上限）を追加し、`sparse_by_wire` / `sparse_by_local` を含む登録数が上限に達した場合は fail-closed でバインド拒否するよう実装する。あわせて `ids/mod.rs` 冒頭の未同期な旧 module doc コメントを 3-tier 実装と上限契約に合わせて更新する。
2. ユニットテストで以下を固定する:
   - `0x1000_0000` 帯のユーザーノード・低番地シーンノード・高番地スパース ID を混在登録しても、総エントリ上限を超えた挿入が確実に拒否され、既存マッピングやメモリ上限を破らないこと。
   - `SLOT_ABSENT`（`u32::MAX`）・`TRASH_ENTITY_ID` のバインドが引き続き拒否され、既存マッピングを汚さないこと。
   - アンバインド／再バインドで総エントリ数カウントおよび正逆整合性が保たれ、不整合が自動修復でごまかされないこと。
3. `client/host-server/src/sim/` の `SimPatch` リマップ・30Hz dirty 変換経路を `WireToLocal` 本番経路へ結線し、未マップ ID・上限超過 ID が Arena リサイズを起こさず fail-closed スキップされることを結合テストで確認する。
4. `cargo test -p alchemy-shared-sim -p host-server` および `cargo clippy --all-targets -- -D warnings` が緑である。
5. [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) と [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md) の `ids::WireToLocal` 未配線メモを更新する。

## 主変更境界

- `client/shared-sim/src/ids/{mod.rs,tests.rs}`（必要に応じ 500 行以下へサブモジュール分割）
- `client/host-server/src/sim/`（`WireToLocal` 保持・`SimPatch` リマップ・フレーム出力結線）
- `.workspace/0_doc/architecture/current/{11_host_server.md,12_shared_sim.md}`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
