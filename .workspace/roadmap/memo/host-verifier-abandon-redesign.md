# Alchemy メモ — world-server による host-server 検疫（Spot-Check）を断念し、信頼境界を再設計する

* **種別**: `memo/` 作業メモ。正本ではない
* **日付**: 2026-12-02
* **関連**: [`world-server/lib/world/verifier.ex`](../../../world-server/lib/world/verifier.ex) · [`verifier/ripple_engine.ex`](../../../world-server/lib/world/verifier/ripple_engine.ex) · [`scene_store_sim_arena.md`](../scene_store_sim_arena.md) §5 · [`slices/x0112-verifier-ripple-b-plan.md`](../slices/x0112-verifier-ripple-b-plan.md) · [`slices/x00e5-op-chain-room-snapshot.md`](../slices/x00e5-op-chain-room-snapshot.md) · [`slices/x0105-kick-deny-list.md`](../slices/x0105-kick-deny-list.md) · [`trust-boundary.md`](../../0_doc/architecture/trust-boundary.md) · [`.cursor/rules/license-and-boundaries.mdc`](../../../.cursor/rules/license-and-boundaries.mdc)
* **目的**: 「world-server が host の計算正当性を検疫する」構想を不可能と判断した理由、採用した線引き（B 案）、悪意ある host / 参加者を前提にした回避手段を残す

---

## 1. 判断

world-server から host-server の **計算正当性** を保証することは不可能と割り切る。
`World.Verifier` の Spot-Check 構想（フレーム単位の改ざん検知）は追わない。

代わりに **B 案「ライブは主催者 host を信頼し、ルーム外へ波及するものは world-server が検証し、client は常に自衛する」** を採る。

---

## 2. 不可能と判断した理由

* host は利用者マシン上で HostSupervisor が spawn する。実行環境は利用者の支配下にある
* 署名（30Hz 署名デルタ）が証明するのは「誰が出したか」まで。改ざん host も正しく署名できる
* XPBD 60Hz の再実行検算は、浮動小数点の非決定性とコストで非現実的（host に計算を委ねる意味が消える）
* 統計ヒューリスティックは suspect 止まりで保証にならない（偽陽性・偽陰性）
* TEE / remote attestation は PC VR の前提にできない
* 現状も `spot_check/4` の呼び出し元は未配線。捨てて失うのは期待のみ

---

## 3. 線引きの比較と採用

| 案 | 体験 | コスト | 守れるもの |
|:---|:---|:---|:---|
| A. すべてサーバ権威（物理もサーバ） | 遅延増・掴み/物理の手応え低下 | 人数×ルーム数でサーバ代膨張 | ライブの正しさ |
| **B. ライブ信頼・波及は検証（採用）** | host 60Hz 物理をそのまま活かす | 検証は波及操作の時だけ | 正本データ・他ルーム・他ユーザー資産 |
| C. すべて host 信頼 | B と同じ | 最小 | ほぼ何も守れない |

採用理由:

* VR は手応え（遅延・酔い）が体験の質を決める。A は Alchemy の強み（host XPBD 60Hz・楽観予測）を潰す
* Resonite（ユーザー host 権威）・VRChat（owner client 権威）も実質 B。ライブ改ざん防止は諦め、アカウント・資産・永続データとモデレーションを守る
* VR の実害の大半（嫌がらせ・クラッシャー・資産窃取）は host 検疫では防げず、client 自衛と永続化境界で守るもの
* C は 1 人の悪意 host が正本や他人の所有物を書き換えられるので不可

---

## 4. 三層の保証（B 案の中身）

前提: host は「ルーム主催者が信頼を引き受ける存在」。悪意ある host・悪意ある参加者は **常に居るもの** として設計する。

### 4.1 境界の基準

ライブ / 永続ではなく **「そのルームの外に波及するか」** で線を引く。
永続化（Save / RoomSnapshot）だけでなく、所有権移動・アイテム付与・将来の課金（④ market）など、ルーム外に効く操作はすべて world-server 側で検証する。host が「A さんにアイテムを渡した」と主張するだけでは成立させない。

### 4.2 層ごとの保証

| 層 | 保証する | 保証しない |
|:---|:---|:---|
| **host（ライブ）** | 署名 + `host_sub` による出所追跡（否認不能） | ライブフレームの物理的正しさ・host メモリ改ざんの検出 |
| **world-server（波及）** | Save / RoomSnapshot / 所有権・付与操作をサーバ側で schema・finite・ManifestSeal・サイズ・`op_chain_hash` 検証 | 公開ルームで任意 host が誠実であること・自動 BAN 判定 |
| **client（自衛）** | 悪意 host でもクラッシュしない（decode 上限・generation/revision ゲート）・自分のアカウントと資産を失わない | host 経由で届く他者表現の真正性 |

---

## 5. 脅威モデルと回避手段

方針:

* **悪意ある host に入ってしまった** → ユーザーがその host から **離れる** ことで回避する
* **悪意ある参加者が居る** → host（の主催者）が **キック** することで回避する

### 5.1 キックは二層に分ける

現行 kick（x0105 `POST …/kick`）は **owner のみ**。一方 Alchemy では owner 以外（`eligible_host_subs`・handover 引き継ぎ）が host を務めうる。

| 権限 | 担い手 | 効果 | 理由 |
|:---|:---|:---|:---|
| 永続 kick（`denied_subs` + 鍵ローテ） | **owner のみ（現行維持）** | 再入室不可 | ルーム外に波及する＝ world-server が検証する側 |
| セッションからの追い出し | **active host** | そのセッションの sim・配信から外す | host は計算を握っており止められない。止められないものは権限として認める |

host == owner なら両方同一人物。owner でない host に `denied_subs` を触らせると、悪意 host が他人を永久に締め出せるので不可。

### 5.2 脅威別の回避

| 脅威 | 回避 | 担い手 | 現状 |
|:---|:---|:---|:---|
| 悪意ある host | ユーザーが離脱する | client（host 非協力でも Leave 完了） | 保証の明文化が必要 |
| 悪意ある参加者（セッション内） | host がセッションから外す | active host | 未実装 |
| 悪意ある参加者（再入室） | owner が kick（拒否リスト + 鍵更新） | owner（world-server 検証） | x0105 done |
| 悪意ある host（owner 以外） | owner が kick して host を降ろす | owner | **x010e** done（deny+rotate と同 CAS で lease/claim/overlay クリア） |
| 嫌がらせ（音声・アバター） | 各自がミュート・ブロック | client | 未実装 |

### 5.3 「離れれば回避できる」を成立させる client 条件

保証する:

* Leave は host の協力なしで完了し、host が無応答・大量送信でも client はクラッシュしない
* システム UI（Dash・Leave）は host が描画・偽装・遮蔽できない（偽ログイン画面等のフィッシング防止）
* ユーザーの身元（`sub`）やシステム UI 上の表示名を host 由来の値で上書きさせない
* 拒否リストの操作は owner のみ（host に委ねない）
* kick 後は `room_key_epoch` が進み、対象は新しい暗号化通信に参加できない

保証しない:

* host による他参加者の偽装（アバター・位置・存在。他者の表現は host 署名しか持たない）
* 発行済み Room Token の即時失効（TTL まで有効。ただし新 epoch AEAD で実質締め出し）
* 離脱後に host が自分のアバターを残すこと（資産・アカウントには影響しない）

---

## 6. 未決事項

1. ~~`World.Verifier.AuditEngine` / `spot_check/4` の扱い~~ → **x0112**: `RippleEngine` / `verify_ripple/3` に改名・再定義。Frame Spot-Check は追わない
2. ~~③ Proprietary「Spot-Check 詳細」表記~~ → **x0112**: `LICENSE` / `README` / `license-and-boundaries` から Frame Spot-Check 約束を外し、pgvector + 任意 `RippleEngine` 注入に整理
3. ~~`op_chain_hash` の役割書き換え~~ → **x0112**: `scene_store_sim_arena.md` §5 を「永続化整合 + 通報証拠」へ更新
4. 公開・常設ルームの host 選択（公式 host / 認証済み host）を誰が担うか
5. 通報導線: client が受信した署名済みフレームを証拠として提出できる形にするか
6. ~~`trust-boundary.md` 三層表~~ → **x0112**: B 案の三層を正本へ反映。~~kick / outbox 行~~ → **x0114**（P1-4）

---

## 7. 次に着手する候補（優先順）

1. **参加者一覧からの kick**（現状は `sub` 手入力。`dash/room.rs` に「Participant list later.」）
2. **client 側のミュート・ブロック**（host / owner に依存しない自衛）
3. active host によるセッション追い出し
4. ~~owner kick 対象が `active_host_sub` のときの lease / claim 即時解除~~ → **x010e** done
5. Leave・システム UI 非偽装の保証を client 保証表に明文化

---

## 8. やらないこと

* フレーム単位 Spot-Check の配線
* サーバ側での XPBD 再シミュレーション
* owner 以外の host に `denied_subs` 操作権を与えること
* 検疫を諦めたことを理由に、署名検証・Room Token・ManifestSeal・decode 上限を弱めること
