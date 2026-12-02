# Alchemy — 提案統合一覧（まとめ / 2026-12-02）

> 根拠: [Opus](opus/opus-specific-proposals-2026-12-02.md) · [GPT](gpt/gpt-specific-proposals-2026-12-02.md)  
> 弱点の解消手順は [improvement-plan](improvement-plan-2026-12-02.md) へ。ここは減点しない前向き提案のみ。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 実装すれば価値が上がるが、現状は加点も減点もしない |

---

## 方針・門番（B 案の先）

- **Verifier を「波及操作検証」へ改名・再定義** `0`（双方）
  > Spot-Check 名をやめ、Save / RoomSnapshot / 所有権・付与の検証フックへ。overview / trust-boundary を B 案に合わせる（文書不一致は弱点側でも計上）。

- **active host によるセッション追い出し（永続 deny とは別レーン）** `0`（Opus）
  > メモ §5.1 の二層 kick。host_control 署名で Intent 破棄・Presence 外し。

- **Permissions UI・参加者一覧からの kick** `0`（Opus）
  > 現状は sub 手入力。「Participant list later」を埋める。

- **client 自衛の mute/block・システム UI 非偽装の保証表化** `0`（双方）
  > Spot-Check 断念後の B 案を体験面で成立させる。

- **計画的ホスト交代の make-before-break** `0`（Opus）
  > `host-handover-no-rejoin.md` の阻害 5 点を一続きのスライス列に。

---

## シミュレーション・配送

- **SceneStore 性質テスト・op_chain を通報証拠へ** `0`（Opus）
- **AOI 単位 snapshot と backpressure SLO** `0`（GPT）
- **EpochSheet 引退 / SimArena Ring3 正本化の期日** `0`（Opus；弱点の先）
- **hot-path 計測の metrics 公開（全 heap 宣言は測ってから）** `0`（GPT）
- **LBVH Karras・Dual-AST・audio / OSC（目標）** `0`

---

## assets / 配布

- **Origin Cert 鍵履歴・Spatial VCS clone/fetch** `0`（双方）
- **読み取り系の緩い RL** `0`（Opus）
- **署名付き Windows bundle / SBOM / 自動更新** `0`（双方；SendInput 利用で署名価値上昇）
- **長時間 soak + SLO dashboard** `0`（GPT）

---

## Optional / 連合

- **Billing / market（BSL-1.1）・S2S 連合・Relay QoS** `0`
  > ディレクトリ未設置。B 案で「ルーム外波及は world 検証」と線が引けたので導入時の責務は明確。
