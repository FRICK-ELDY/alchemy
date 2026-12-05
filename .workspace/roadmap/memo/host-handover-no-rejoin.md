# Alchemy メモ — 0秒ホストフェイルオーバーをやめ「誰も再入室・ローディングを挟まない」ホスト交代にする

* **種別**: `memo/` 作業メモ。正本ではない
* **日付**: 2026-12-02
* **関連**: [`protocol/src/generation_gate.rs`](../../../protocol/src/generation_gate.rs) · [`protocol/peer-delivery.md`](../../../protocol/peer-delivery.md)（`…/manifest`・`…/sim_state` 行） · [`slices/x0080-host-handover-and-takeover.md`](../slices/x0080-host-handover-and-takeover.md) · [`slices/x00a1-handover-accept.md`](../slices/x00a1-handover-accept.md) · [`0_doc/architecture/overview.md`](../../0_doc/architecture/overview.md) · [`host-verifier-abandon-redesign.md`](host-verifier-abandon-redesign.md)
* **目的**: 設計図の「0秒ホスト移譲」が protocol と両立しない理由、置き換える目標、計画的退場から先に実装する手順と現状の阻害点を残す

---

## 1. 判断

* **0秒ホストフェイルオーバーはやめる**（`overview.md` の 0 秒表記は本メモと同日に修正済み）
* 新しい目標: **ホストがログアウトしても突然死しても、誰一人として再入室（Re-join）やローディング画面を挟まない**
  * 「一瞬止まって見える」は許容する。「世界が消える・Dash に飛ばされる・Join し直す」は許容しない
* 退場を 2 種に分け、**計画的退場（ログアウト・通常終了）を先に**実装する。異常終了（クラッシュ・停電・回線断）は後段

---

## 2. 0秒が protocol と両立しない理由

protocol が禁じているのは「host 交代」ではなく **「world の証明なしの交代」**。

* `…/manifest`: 同一 `host_generation` 内は `host_pub` 固定（不一致は discard）
* `decide_gen_rev`: generation の上昇は world 証明済み HostAttestation があるときだけ `AcceptNewGeneration`

ここから:

* **計画的退場**: 新 host B が gen+1 の Attestation を world から得るまで client は B を受け入れない。最低 1 回の world 往復が入り、0 秒にならない
* **突然死**: 「A が死んだ」を誰が決めるかが本質。B が自己判断で即昇格すると、A が一時的な回線断だっただけのとき **二重 host（split-brain）** になる。それを防ぐのが world の直列化（lease TTL）で、これは必ず TTL 分待つ

→ 0 秒は「world が交代を直列化する」安全設計と原理的に両立しない。安全側（protocol）を正とし、体験目標を置き換える。

---

## 3. 目標の分解

| 性質 | 保証する | 保証しない |
|:---|:---|:---|
| 接続 | 参加者は Join し直さない（Room Token・Room 鍵・Zenoh セッションを維持。Intent セッションは裏で張り替え） | 交代中に送った Intent の到達 |
| 表示 | generation が上がっても client は世界表示を消さない（最後の状態を保持し差分適用） | 交代中の他者の動きの連続性 |
| UI | 交代中に Dash を強制で開かない。控えめな「ホスト交代中」表示のみ | 交代所要時間の上限（実測で決める） |
| 自アバター | client ローカル予測で動き続ける | 交代中の物理インタラクション（掴み・衝突）の継続 |
| 安全 | 交代は world 証明の gen+1 のみ。二重 host は generation ゲートで旧側を拒否 | — |

---

## 4. 現状の阻害点（2026-12-02 時点）

1. **旧 host を先に止めている**: `session_flow.rs` `worlds_leave` が `maybe_handover_before_leave` の直後に `stop_supervised_host`。新 host が旧 host から状態を取れない
2. **planned handover 起動が未使用**: host-server には `ALCHEMY_HOST_BOOT_MODE=planned_handover` + `ALCHEMY_PREV_HOST_PUB` で `…/sim_state` を取得して再開する経路があるが、`client/app` はこれを設定しない（新 host は常に cold start）
3. **world が指名と同時に dormant**: ~~x00a1 nominate で `active_host_sub = null`・`dormant`~~ → **#445 で解消**（nominate は candidate のみ記録し旧 host / lease を維持。accept で cutover claim）
4. **client が generation 上昇で世界を空にする**: `scene.rs` `reset_for_host_generation` が `WorldView`・scene meshes・`box_defs` を全消去 → 実質ローディング
5. **フレーム停止 10 秒で Dash 強制オープン**: `session_flow.rs` の stall 経路が Room タブの Waiting へ切り替える

---

## 5. 計画的退場の手順（make-before-break）

1. **指名**: A が B を nominate。world は `handover_pending`。**`active_host_sub = A` と lease を維持**（dormant にしない）
2. **受諾**: B が accept → world が B の `host_pub` に **gen+1 の HostAttestation** を発行（ここで world 証明が入る）
3. **待機起動**: B が `planned_handover` + `ALCHEMY_PREV_HOST_PUB=A` で host-server を起動し、A から `…/sim_state` を取得。A は export 時点で物理を **凍結**（発散防止）し、最後の Frame / Presence は出し続ける
4. **切替**: B が gen+1 の Manifest・Presence・初回 Frame を公開。client は generation ゲートで B を採用し `host_pub` を差し替え、**表示は消さず差分適用**。Intent は裏で再バインド
5. **旧 host 終了**: A は B の稼働（world 上 `active_host_sub = B` へ CAS、または B の gen+1 Manifest 観測）を確認してから停止し、A の client が退出
6. **失敗時**: タイムアウトで A が凍結を解除して host 継続、または従来どおり dormant へフォールバック

体感停止は主に手順 3〜4（状態転送＋初回公開）。B の host-server を手順 2 の直後に事前起動しておけば短くできる見込み（実測は未実施）。

### 5.1 層ごとの変更

| 層 | 変更 |
|:---|:---|
| protocol | ほぼ不要。`peer-delivery.md` に「gen 上昇時も client は表示をリセットしない」意味付けを追記 |
| world-server | `handover_pending` 中も旧 `active_host_sub`・lease を維持し、新 host 稼働で CAS 入れ替え |
| host-server | export 後の凍結、新 host 稼働確認後の自己終了 |
| client | Leave を make-before-break に変更、新 host を `planned_handover` で起動、`reset_for_host_generation` を差分適用型へ、stall 時の Dash 強制オープンを控えめ表示へ |

### 5.2 要確認

* **Presence スロット（`user_root`）の継続性**: 新 host で割り当てが変わると全員のアバターが一瞬入れ替わって見える。`sim_state` は entity と holder を持つが、スロット表まで引き継ぐかは未確認
* 交代中に旧 host の seal / attestation の TTL が切れた場合の扱い
* B が悪意ある A から受け取る `sim_state` は既存どおり検疫してから再開（`host-verifier-abandon-redesign.md` の B 案前提）

---

## 6. 異常終了（後段）

* lease TTL / liveliness 検知待ちは不可避（数秒の停止を許容）
* 同じ client 側の仕組み（表示保持・控えめ表示・Intent 裏張り替え）を流用し、ローディングなしは維持する
* 引き継ぎ元は既存 `CrashPromote`（旧 host snapshot が取れれば利用、なければ受信済み状態から）。物理の精度は落ちる
* 引き受け候補は `eligible_host_subs` かつ「ホスト引き受け ON」の参加者。昇格の権威は world（lease 失効 → takeover CAS）

---

## 7. やらないこと

* world 証明なしの自己昇格（0 秒移譲）
* 同一 generation 内での `host_pub` 差し替え許容など、generation ゲートの緩和
* 交代を理由にした Room 鍵の不要なローテ（参加者の復号が途切れる）
* 異常終了を計画的退場より先に作ること
