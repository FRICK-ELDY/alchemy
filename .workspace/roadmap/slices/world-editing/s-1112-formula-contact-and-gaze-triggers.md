---
id: s-1112
slug: formula-contact-and-gaze-triggers
status: done
area: [shared-sim, host-server, protocol, app]
surface: [desktop, vr]
---

# s-1112 — Formula の接触（`OnContactEnter` / `OnContactExit`）および視線（`OnGazeEnter` / `OnGazeExit`）イベントトリガー追加

> 対応 Issue: [#1112](https://github.com/FRICK-ELDY/alchemy/issues/1112)  
> 親計画: [avatar-interaction-xr-voice-plan.md](../../memo/avatar-interaction-xr-voice-plan.md) · 参照: [11_host_server.md](../../../0_doc/architecture/current/11_host_server.md) · [12_shared_sim.md](../../../0_doc/architecture/current/12_shared_sim.md)

**届ける結果（体感 1 文）:** ボタンや掴みだけでなく、「触れたら開く扉」「視線を合わせたら光る仕掛け」を Formula ノード／DSL の両方から組んでホスト権威で安定実行できる。

## 保証する / しない

| 保証する | 保証しない |
|:---|:---|
| `FormulaOp` に `OnContactEnter = 55`, `OnContactExit = 56`, `OnGazeEnter = 57`, `OnGazeExit = 58` を追加し、`formula_ir` / `formula_impulse` / `formula_dsl` / `formula_connect` / `node_catalog`（全 59 種 1:1 網羅）/ `dual_editor` を一貫更新する | クライアント自己申告の「接触した／見た」イベントパケット新設（サーバー側権威のみを採用） |
| `host-server` 60Hz tick で物理接触ペア（`spatial/`・AVBD 接触結果）およびサーバー側保持の参加者頭部ポーズからの OBB レイ交差判定（最大距離クランプ・評価上限付き）を評価し、再利用スクラッチ経由で定常ゼロアロケーションにエッジ供給する | 厳密な眼球トラッキング（Eye Gaze）の生体データ配信、`InputEvent` 経由のリアルタイム頭部回転ストリーム新設（サーバー側保持の `user_root` ワールド姿勢 `-Z` を評価）、および複雑な凹メッシュへの毎 tick ポリゴン単位レイキャスト |
| 初回 tick のベースライン初期化によりルーム入室・コンパイル直後の誤発火を防ぎ、`sim_state.proto` の後方互換フィールド（`PROTOCOL_PIN` 非変更・`decode_limits` 検疫付き）で `prev_contact` / `prev_gaze` を handover 引き継ぎする | 既存 `FormulaOp` `0..=54` の識別子変更や、新規外部クレート追加 |

## 完了条件

1. `client/shared-sim/src/dual_ast/ast/formula_types.rs` に 4 つの `FormulaOp`（`55..=58`）を追加し、`node_catalog/` の compile-time 1:1 網羅検証・`formula_connect/` のポート定義・`formula_dsl/` の `on contact_enter(entity(id))` 等 4 構文および `parse(format(ast)) == Ok(ast)` 往復同値テストが緑である。
2. `dual_ast/kernel/` の `step_split_*` 入力へ接触済み／注視済みエンティティ集合（固定上限・再利用スクラッチ）を追加し、立ち上がり（`!prev && curr`）で `*Enter`、立ち下がり（`prev && !curr`）で `*Exit` のみ発火、初回ベースライン tick で誤発火しないことをユニットテストで固定する。
3. `host-server` 60Hz tick で以下を実装し、結合テストで検証する:
   - 物理接触ペアから対象 `source_entity` の接触ビットを抽出して供給。
   - 参加者頭部レイ（有限値検証・最大距離 `<= 20.0 m`・同時評価数上限付き）と対象 `source_entity` OBB の交差判定で注視ビットを抽出して供給。
   - 視線・接触のどちらも既存の `FormulaOp` Ring 1 レート制限（10 writes/sec）および `EDIT_SCENE` / 削除エンティティ防御を迂回しない。
4. `protocol/proto/sim_state.proto` と `host-server` handover 経路に `prev_contact` / `prev_gaze` の後方互換フィールド＋`decode_limits` 上限検証を追加し、handover 前後で不要なエッジ再発火が起きないことをテストで確認する。
5. `client/app/src/dual_editor/`・`node_browser` から 4 トリガーの生成・配線・DSL Apply が通ることを確認し、`11_host_server.md`・`12_shared_sim.md`・`07_protocol.md` を同期する。

## 主変更境界

- `client/shared-sim/src/dual_ast/{ast/formula_types.rs,ast/formula_dsl/,ast/formula_connect/,kernel/}`
- `client/shared-sim/src/node_catalog/{formula_core.rs,formula_ext.rs,formula_ports.rs}`
- `client/host-server/src/sim/`（接触・頭部視線エッジ抽出、handover シリアライズ）
- `protocol/proto/sim_state.proto`・`protocol/src/decode_limits/`
- `client/app/src/dual_editor/`
- `.workspace/0_doc/architecture/current/{07_protocol.md,11_host_server.md,12_shared_sim.md}`

← [親計画](../../memo/avatar-interaction-xr-voice-plan.md) · [目次](../../README.md)
