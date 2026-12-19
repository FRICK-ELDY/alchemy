---
id: x012a
slug: inspector-net-volatile-scrub
status: done
---

# x012a — Inspector ネット揮発スクラブ

> **ID:** `x012a` · **slug:** `inspector-net-volatile-scrub` · **status:** `done` · **area:** `[protocol, relay, host, client, docs]` · **depends_on:** `[x00f2, x00f3, x00f4]`  
> **優先度:** 体験本線 F1-3 後続（Feel wiring）  
> **体感 1 文:** Inspector で位置をドラッグしているあいだ、他プレイヤーにも物体が追従して見え、離した瞬間だけ共同編集ストアに 1 回確定する。

根拠: [feel_edit_experience.md](../feel_edit_experience.md) §4.1 · Lens 正本 §4.4 · [x00f4](x00f4-drag-volatile-commit.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| Desktop Lens POS: ドラッグ中 `…/edit` **0**；`…/scrub` に throttled（≤30Hz）揮発 put | XR Inspector スクラブ本配線 |
| Host: scrub を CRDT / SoftLease / sparse に載せない。次 Frame へ **一時 pose overlay**（dirty 軸・TTL・best-effort） | Grab 離し姿勢の構造 Commit |
| 離し: 既存 x00f4 どおり dirty 軸のみ 1 `EditProposal`；accept 後 overlay 解除 | SoftLease を揮発ゲートにする／物理 Grab と統合 |
| Grab `holder` 占有 entity への scrub は **POS/ROT discard**（**SCALE-only は適用可** · s-696） | 軌跡完全再生・確実配送・Save pose 永続 |
| 自クライアント: 既存 `pending_local` > Frame 優先を崩さない | guest↔guest 直購読 |
| `peer-delivery.md` `…/scrub` 行；relay ACL を `…/input` 同型で拡張 | 新規クレート |
| Overlay は entity 単位 **last-writer-wins**（任意 Session-bound が上書き可・TTL 200ms） | SoftLease による揮発ゲート；revoke 直後の即時 purge |

## ワイヤ

- Proto: `InspectorPosScrub`（`alchemy.scrub`）
- Key: `…/scrub`（`scrub_key` / `SCRUB_KEY_LOCAL`）
- AEAD: `AeadKind::InspectorScrub`（WireClass::Input 天井）
- `PROTOCOL_PIN` = `alchemy-protocol/0.26.0-x012a`

## 完了条件

1. Desktop scrub 中に `…/scrub` put があり、`…/edit` は 0。
2. Host overlay が Frame に一時反映され、他クライアントが pose プレビューを見える経路がある。
3. 離し 1 Commit・accept で overlay 解除。Grab hold 中は POS/ROT scrub discard（SCALE-only は s-696 で適用可）。
4. 関連テスト Green・roadmap / feel 更新。

## 触ったファイル

- `protocol/proto/scrub.proto` · `protocol/src/{lib,wire_aead,wire_crypto,decode_limits}.rs` · `peer-delivery.md`
- `relay-server/config.wan.json5` / `config.wan.e2e.json5`
- `client/app/src/spatial_lens/inspector_edit.rs` · `surface/desktop/mod.rs` · `intent_session.rs`
- `client/host-server/src/{scrub,host_loop,main}.rs`
- [feel_edit_experience.md](../feel_edit_experience.md) / [README.md](../README.md)

← [目次](../README.md)
