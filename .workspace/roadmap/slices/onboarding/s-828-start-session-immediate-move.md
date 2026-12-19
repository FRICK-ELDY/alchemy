---
id: s-828
slug: start-session-immediate-move
status: planned
area: [client]
surface: [desktop]
depends_on: []
---

# s-828 — Start session 入室直後にすぐ WASD 移動＆視点追従できるようにする

対応 Issue: [#828](https://github.com/FRICK-ELDY/alchemy/issues/828)

## 届ける結果

Windows Client で `Create new world` → `Start session` を押してワールドに入室した直後から、追加の操作なしで WASD 移動でき、カメラ（View）も移動に正しく追従する。

## 再現症状（[#828](https://github.com/FRICK-ELDY/alchemy/issues/828)）

- **環境**: Windows Client（Desktop）
- **手順**: `Create new world` から `Start session` を押してワールドへ入室し、直後に WASD で移動する
- **現状**: Box（移動対象／プレイヤー側エンティティ）のみが動き、View（カメラ）が追従しない

## 保証する / 保証しない

- **保証する**:
  - `Create new world` → `Start session` でワールド入室した直後、WASD 入力に応じて移動体と View（カメラ）が同期して追従する
  - 入室直後のフォーカス／カメラ追従／入力モード初期化漏れ（Dash 終了〜Session 開始遷移の順序不備等）を再発防止テスト（ユニット／統合テスト）で担保する
- **保証しない**:
  - VR / Web Guest 固有のロコモーション仕様変更（Desktop 以外の入力系は本スライス範囲外）
  - 既存のカメラ操作キー割り当てや移動速度チューニングの変更

## 完了条件

- [ ] `Create new world` → `Start session` 遷移で、入室直後に Box のみ動いて View が追従しない原因を特定し修正する
- [ ] 入室直後の状態（カメラ追従・入力ルーティング・セッション遷移）に関する回帰テストを追加し、`cargo test` が通る
- [ ] Windows Client 実機で `Create new world` → `Start session` → 直後に WASD 移動し、View が追従することを確認できる状態にする
- [ ] 完了 PR で本スライスの `status` を `done` に更新し、PR 本文に `Closes #828` を記載する
