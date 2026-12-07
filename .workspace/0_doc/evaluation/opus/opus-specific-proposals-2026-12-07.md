# Alchemy — 提案詳細（第1評価者 Claude Opus 5.5 / 2026-12-07）

> 評価対象コミット: `85d06e2`（当時の fix/497 の HEAD。現在の `main` `5194ee1` と同一ツリー）。提案は「現時点で存在しないが、入れるとプロジェクトの価値が上がるもの」で、加点も減点もしない（`0`）。
> weaknesses の改善方針（減点の解消手順）とは重ねず、それ以外の「次の一歩」を挙げる。前回提案のうち実装されたもの（`World.Verifier` の波及検証への改名・relation outbox の滞留メトリクス・client 側のミュート / ブロック・EpochSheet 引退計画の明文化）は外した。
> Proprietary（pgvector 閾値・Spot-Check 統計）は OSS ツリーに求めない。第2評価者（`gpt/`）の文書は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

---

## 運営側コア

### world-server

- **入口ゲートを 1 本のパイプライン（`AccessGate`）に集約する** `0`
  > 現在 `room_controller.ex`（1,377 行）では、visibility ACL → content rating → ToS → deny-list → 監査ログ書き込み、の順序が各アクションの `with` に個別に書かれている（`show` は L186-197、`create` は L209-224 など）。順序自体は正しく、述語も 1 つずつに集約されているが、新しい入口を足すたびに「どの門をどの順で通すか」を手で再現する必要がある。`AccessGate.run(conn, room, [:visibility, :rating, :tos, :deny])` のような宣言的なパイプラインにすると、入口ごとの差分（nominate は rating を見ない等）が 1 か所の表で読める。Ash の policies に寄せる手もあるが、当日の `ash` アドバイザリ（policies 前に hook が走る）を見ると、自前の小さなパイプラインのほうが保証を読みやすい。

- **接続監査ログと音声通報の個人データ運用（開示・削除・保持期間）を文書と mix タスクにする** `0`
  > 接続監査ログは IP / port / 証明書指紋を 90 日、通報は 180 日保持する（`connection_audit_log.ex` L52-53、`voice_reports.ex` L24-26）。アカウント削除時に `user_id` 行をどう扱うか、本人開示請求にどう応えるか、オペレーターのクリップ取得監査（`fetch_clip/2`）の保持期間（現状は無期限）を、`world.audit.*` / `world.voice_report.*` の mix タスクと運用手順に落とすと、GDPR / 個人情報保護法の説明責任を果たしやすい。

- **Permissions UI と参加者一覧からの kick（継続）** `0`
  > Dash の kick はまだ sub 手入力（`dash/room.rs` L275「Participant list later.」）。Presence の参加者表から選べるようにし、editor / eligible host / denied の 3 リストを同じ画面に並べると Resonite の Permissions パネル相当になる。

- **Room 鍵の push 型 epoch ヒント（継続）** `0`
  > kick 後の追い出しは host の ≈3 秒 probe か IPC に依存する（`kick_evict.rs` L9）。署名付きの「epoch が進んだ」ヒントを Zenoh で流せば、client / host とも 1 往復で反応できる。

- **署名付き HostDelegation、S2S 連合・World 一覧交換（目標・継続）** `0`

### auth-server

- **アドバイザリのトリアージ手順を定型化する** `0`
  > 当日の `ash` アドバイザリ（EEF-CVE-2026-137446・LOW）は、generic action と policies を使っていない auth / world では悪用経路が無いが、`hex.audit` は依存を更新するまで赤いままになる。依存更新は guardrails 上「人に回す」対象なので、`.workspace/0_doc/manual/` に「影響判定（使っている機能か）→ 判定記録 → 更新 PR の承認 → 再監査」の手順と記録テンプレを置くと、ゲートを緩めずに止まっている時間を短くできる。

- **年齢区分の再評価タイミングを refresh 時に明示する** `0`
  > `age_tier` は JWT 発行時に固定される（`auth-server.md` L17）。誕生日をまたいだ利用者が `adult` に上がるのは次のログイン / refresh 時であることを client の UI（「年齢区分は次回サインイン時に更新されます」）と保証表に書いておくと、問い合わせを減らせる。

### assets-server

- **読み取り系（`GET /blobs/:blake3`・`drive/*`）の緩い rate limit（継続）** `0`

---

## 共通契約層

### protocol/ ・ client/shared-sim

- **SceneStore の性質テスト（シード固定のランダム op 列）（継続）** `0`
  > 「同じ op 集合なら適用順によらず収束する」「親鎖に循環が生じない」「Reject は状態を変えない」を不変条件で縛る。proptest は新規依存なので、まず手書きの xorshift で始めればよい。

- **音声チェックポイントの欠落率を受信側メトリクスにする** `0`
  > 通報クリップの `:partial` / `:unverifiable` は「なぜフレームが欠けたか」を保証しない（`audio_wire.rs` L24-26）。受信側で checkpoint の完全 / 不完全の比率を `RxStats` に足しておくと、WAN 品質の問題と改ざんの疑いを運用者が区別しやすくなる。

- **`op_chain_hash` を EditCommit に載せ、通報時の証拠チェーンにする（継続）** `0`
  > 音声通報で「送信者の署名 + world の発行台帳」による帰属ができたので、同じ型を空間編集（悪意ある host の改変）にも広げられる。

- **LBVH の Karras 並列構築、Dual-AST Kernel・tracking / client_info proto（目標・継続）** `0`

---

## ホストユーザー端末

### client/app ・ client/host-server

- **音声 P2P 波に向けて、`allow_p2p` の判定入力（相互フレンド・年齢区分・S2S 失敗時の deny）を今のうちにテスト表として固定する** `0`
  > `World.VoiceRouting.allow_p2p/1` は本波では定数 `false`（`voice_routing.ex` L1-23）。将来の判定表（minor → 常に deny、非相互フレンド → deny、照会失敗 → deny）を先に「期待値の表」としてテストに書いておけば、P2P 波で中身を差し替えたときに既定安全側が崩れていないことを即確認できる。

- **システム UI 非偽装（Dash・Leave・ログイン・通報）の保証を client.md の保証表と回帰テストに明文化（継続）** `0`
  > 通報 UI と Voice UI が増えたので、host 由来の名前・テクスチャでこれらのシステム UI を偽装できないことを保証表の 1 行にし、回帰テストを置く価値が上がった。

- **計画的ホスト交代の make-before-break 化（継続）** `0`
  > #445 で nominate 時に host を降ろさないようになったが、`planned_handover` 起動・generation 上昇時の世界リセット・stall 時の Dash 強制表示は残る。

- **音声のエコーキャンセル（AEC）と ML ノイズ抑制（目標）** `0`
  > `audio-core` は AEC / ML ノイズ抑制を非保証にしている（`lib.rs` L20）。スピーカー出力で使う Desktop 利用者が増えると必要になる。WebRTC の AEC3 相当を外部依存として入れるなら人の承認が要るので、まずは NullAEC の注入点だけ用意しておくとよい。

- **`interp.wgsl` の実ディスパッチ、Wake-on-Join・貸し出し host プール・OSC Device Input Edge・LOD ビルダー（継続・目標）** `0`

- **Windows 配布物のコード署名と自動更新（継続）** `0`
  > `SendInput` に加えて、マイク入力を扱うようになった。未署名バイナリがマイクとキー注入を使う構図は SmartScreen / EDR の誤検知を招きやすく、署名の価値がさらに上がった。

---

## 転送・公開エッジ

### relay-server / relay-agent / edge

- **mTLS 証明書を部屋に束縛（SAN に room_id / L7 プロキシ）（継続）** `0`
  > 音声キー族は CN 単位の ACL なので、任意の guest が任意の部屋の `…/audio/{sub}` に put できる（`config.wan.json5` L227-232 のコメント）。中身は Room 鍵 AEAD と署名で守られ、受信側は AEAD 前に Fast Discard するが、部屋をまたぐ帯域の浪費は relay で止められない。部屋束縛の証明書があれば ACL で切れる。

- **マルチテナント名前空間・CCU / 帯域 QoS（目標）** `0`

---

## Optional Profile

- **BillingProvider / market-server（目標・BSL-1.1）** `0`
  > ディレクトリ未設置。導入時は直下に BSL-1.1 の `LICENSE` を置く。年齢区分（x0145）が入ったので、課金導線での未成年の扱い（上限・保護者同意）も同時に設計できる。

---

## 横断

### テスト戦略・DX

- **ローカル CI と GitHub Actions のステップ対応表を自動チェックする** `0`
  > 当日の world の 3 件失敗は「GitHub はホスト、ローカルは Docker」という実行環境の差で生まれた。`ci.sh` の各ステップと `.github/workflows/*.yml` のジョブを突き合わせる表（マウントするディレクトリ・環境変数・前提ツール）を `ci.sh --plan` で出せるようにすると、parity 崩れを PR 時点で見つけやすい。

- **ローカル CI のステップ時間と失敗理由を記録（継続）** `0`
  > `target/ci-report.json` にステップ時間・失敗ステップ・失敗理由の分類（コード / 依存アドバイザリ / 環境）を残すと、当日のように 3 種類の原因が重なったときに切り分けが速い。

- **packed revision / overlay CAS のプロパティベーステスト（継続）** `0`

### プロジェクト全体設計

- **未成年保護の 4 層（auth・world・relay・client）を 1 枚の保証表にまとめる** `0`
  > 現在は auth-server.md・world-server.md・trust-boundary.md・client.md に分かれて正確に書かれている。保護者・運営・監査向けには「申告 → claim → 入口ゲート → P2P 不可 → 遮蔽強制 → 通報と帰属検証」を 1 枚に並べ、各層が保証しないこと（申告の真実性・発行済み Token の即時失効など）を同じ表に並べた文書があると、説明責任の観点で価値が高い。
