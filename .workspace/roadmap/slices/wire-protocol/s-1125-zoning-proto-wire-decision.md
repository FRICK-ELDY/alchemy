---
id: s-1125
slug: zoning-proto-wire-decision
status: done
area: [protocol, world, client]
---

# s-1125 — `zoning.proto`（`AgeTier` / `ContentRating`）のワイヤ採用または HTTP 専任整理の確定

> 対応 Issue: [#1125](https://github.com/FRICK-ELDY/alchemy/issues/1125)  
> 親計画: [foundation-hardening-and-retirement-plan.md](../../memo/foundation-hardening-and-retirement-plan.md) · 参照: [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) · [Protection_of_Minors_in_Calling_Services.md](../../Protection_of_Minors_in_Calling_Services.md)

**届ける結果（体感 1 文）:** 未接続のまま残っている `protocol/proto/zoning.proto` について、ピア間ワイヤへ載せるか HTTP JWT＋Room API 専任とするかが明確に確定され、コード・生成物・正本ドキュメントの乖離がなくなる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| 未成年保護・プライバシー最小露出原則（生年月日は絶対にワイヤに出さず、未成年識別子を不要なピアへ露出しない）に基づき、`AgeTier` / `ContentRating` の扱いについて A 案（HTTP JWT + Room API 専任としてピア間ワイヤ非搭載を確定し、未使用 proto 生成物／誤解参照を整理）または B 案（必要な最小フィールドのみ後方互換＋`decode_limits`／`fail-closed` 検疫付きでワイヤ結線）のどちらか 1 つを設計判断として確定・実装する | `auth-server` の `age_tier` 判定や `world-server` の 3 区分ルーム入室ゲート（`all_ages` / `adult_social` / `nsfw`）の緩和 |
| `PROTOCOL_PIN` の無断破壊を起こさず、`protocol/`（`Apache-2.0`）と利用クレート間のテスト・ビルド整合を保つ | 年齢確認（KYC / 決済等）の新規外部プロバイダ導入や新規外部クレート追加 |
| 確定した方針を [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) と [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) に反映し、未接続の宙ぶらりん状態を解消する | Web Guest 独自の年齢確認 UI 新設 |

## 完了条件

1. A 案（推奨候補: `AgeTier` は `auth-server` JWT ＋ `world-server` 入室／P2P 強制 OFF ゲート専任とし、他ピアへ年齢帯を露出しないようピア間ワイヤには載せない；`ContentRating` も Room API 専任）と B 案（特定ピア間メッセージへ `ContentRating` 等を載せる必要がある場合の後方互換搭載）を比較し、採用案と根拠を本スライスまたは ADR 節へ明記する。
2. 採用案に沿ってコードと生成物を整合させる:
   - **A 案採用時**: `protocol/proto/zoning.proto`（および `protocol/src/lib.rs` へ `include!` される生成型 `alchemy_protocol::{AgeTier, ContentRating}`）の廃止削除または「HTTP 契約定数専用」の明示＋未使用ワイヤ記述の除去を行い、全クレートの参照・ビルドが緑であること。
   - **B 案採用時**: 対象 `.proto` への後方互換フィールド追加、`decode_limits`・未知 enum（`0` / 定義外）の fail-closed 検疫、および `host-server` / `client/app` 側での検証テストを追加し、`AgeTier` を他ピアへ不必要に露出しないことを証明すること。
3. 既存の未成年ゾーニングテスト（`auth-server`・`world-server`・`client` の P2P 強制 OFF および非 `all_ages` 入室拒否）がすべて緑であり、1 件も弱体化・削除されていない。
4. `protocol`・影響クレートの `cargo test`・`cargo clippy --all-targets -- -D warnings`（および該当 Elixir テスト）が緑である。
5. [07_protocol.md](../../../0_doc/architecture/current/07_protocol.md) および [trust-boundary.md](../../../0_doc/architecture/trust-boundary.md) の `zoning.proto` 記述を確定方針へ同期する。

## 設計判断（ADR）

- **採用案:** **A 案（HTTP JWT ＋ `world-server` Room API 専任・ピア間ワイヤ非搭載、`protocol/proto/zoning.proto` 廃止削除）**
- **根拠:**
  1. **プライバシー最小露出・未成年保護:** `age_tier` をピア間ワイヤ（Presence / Frame / Input / Audio 等）へ載せると、同室ピアや悪意ある host へ「誰が未成年か」という属性を直接露出してしまい、未成年保護（グルーミング・標的化抑止）に逆行する。生年月日だけでなく年齢帯も他ピアへ配布しない。
  2. **HTTP 制御面と自端末評価で完結している:** 未成年保護の強制ゲートはすべて `auth-server` JWT `age_tier`（x0145）と `world-server` HTTP Room API 門番（`World.ContentRating`・`World.AgeTier`・`World.VoiceRouting.allow_p2p/1`、x0146 / x0147 / x014b）で完結しており、レーティング昇格時も `room_key_epoch` 回転＋再 Token 時の HTTP ゲート再評価で遮断する。クライアント側の UI フィルタ（`client/app/src/prefs/content_rating.rs`）および近接シールド強制（`alchemy-audio-core::shield::AgeTier`）も自端末が保持する JWT のみから fail-closed 評価しており、他ピアの `AgeTier` やピア間 `ContentRating` フィールドを要求する実行時コンシューマは存在しない。
  3. **未使用生成物・誤解の解消（`PROTOCOL_PIN` 非バンプ）:** `alchemy_protocol::{AgeTier, ContentRating}` はどのピア間メッセージにも含まれておらず、`protocol` 外からの参照はゼロだった。`protocol/proto/zoning.proto`・`protocol/build.rs` 登録・`protocol/src/lib.rs` の `include!` を廃止削除することで、`PROTOCOL_PIN` や既存ワイヤ互換性を一切壊さずにコード・生成物・正本ドキュメントを単一正本化できる。

## 主変更境界

- `protocol/proto/zoning.proto`（削除）・`protocol/src/lib.rs`・`protocol/src/tests.rs`・`protocol/build.rs`
- `world-server/lib/world/content_rating.ex`（`@moduledoc` 同期）
- `.workspace/0_doc/architecture/current/07_protocol.md`・`.workspace/0_doc/architecture/trust-boundary.md`・`.workspace/0_doc/architecture/world-server.md`

← [親計画](../../memo/foundation-hardening-and-retirement-plan.md) · [目次](../../README.md)
