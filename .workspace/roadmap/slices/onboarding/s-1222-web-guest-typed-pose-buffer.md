---
id: s-1222
slug: web-guest-typed-pose-buffer
status: planned
area: [client]
surface: [web]
depends_on: [x0165]
---

# s-1222 — Web Guest のポーズを型付き配列で渡す

> 対応 Issue: [#1222](https://github.com/FRICK-ELDY/alchemy/issues/1222)  
> 親計画: [tech-fit-hardening-plan.md](../../memo/tech-fit-hardening-plan.md) · [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md)

**届ける結果（体感 1 文）:** ブラウザの Guest でも、物体が増えたときに受信処理の負荷が増えにくい。

## 背景

- `client/web-guest/src/guest_session.rs` の `open_frame_json` は検証済みの FlatBuffers を JSON に変換して JS に渡す。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| フレームと snapshot のポーズを、再利用する型付き配列で渡す | 3D 描画への移行 |
| 署名と AEAD の検証は wasm 側に残す | 低頻度の manifest 通知の型付き配列化 |
| ビューの寿命を次の呼び出しまでに限定する | — |

## 設計方針

- 位置は `Float64Array`、エンティティ ID と削除対象は `Uint32Array` で渡す。
- u64 の `tick` と `acked_intent_seq` は `BigUint64Array` で渡し、精度を落とさない。

## 完了条件

- [ ] フレームと snapshot のポーズ受け渡しから JSON 変換がなくなる
- [ ] 削除対象と 2^53 を超える u64 の値が正しく渡るテストがある
- [ ] 既存の Web Guest テストが緑
- [ ] [09_client_workspace.md](../../../0_doc/architecture/current/09_client_workspace.md) をコードと同じ PR で更新する
- [ ] 関連する `cargo fmt` / `cargo clippy --all-targets -- -D warnings` / `cargo test` が緑

## 主変更境界

- `client/web-guest/src/guest_session.rs`
- `client/web-guest/src/canvas_pose_json.rs`
- `client/web-guest/src/wasm.rs`
- `client/web-guest/static/`

← [親計画](../../memo/tech-fit-hardening-plan.md) · [目次](../../README.md)
