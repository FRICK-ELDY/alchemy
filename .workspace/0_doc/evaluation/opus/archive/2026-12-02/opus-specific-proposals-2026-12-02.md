# Alchemy — 提案詳細（第1評価者 Claude Opus 5.5 / 2026-12-02）

> 評価対象コミット: `1e4937e`。提案は「現時点で存在しないが、入れるとプロジェクトの価値が上がるもの」で、加点も減点もしない（`0`）。
> weaknesses の改善方針（減点の解消手順）とは重ねず、それ以外の「次の一歩」を挙げる。前回提案のうち実装されたもの（LBVH の refit・EpochXpbd の確保回数テスト・ACL と E2E の突合・スライス完了条件への trust-boundary 常設）は外した。
> Proprietary（pgvector 閾値・Spot-Check 統計）は OSS ツリーに求めない。第2評価者（`gpt/`）の文書は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すればプロジェクトの価値を高める提案 |

---

## 運営側コア

### world-server

- **`World.Verifier` / `AuditEngine` を「波及操作の検証」へ改名・再定義する** `0`
  > 当日メモ（`host-verifier-abandon-redesign.md` §6-1）の未決事項。Spot-Check を追わないと決めた以上、`spot_check/4` という名前と形のまま残すと「いずれ host を監査してくれる」という誤った期待が残る。Save / RoomSnapshot / 所有権移動・付与の検証フック（`verify_ripple/3` 等）に名前を変え、Noop 既定は維持する。あわせて `LICENSE` / `README.md` / `license-and-boundaries.mdc` の③ Proprietary「Spot-Check 詳細」の扱いを商用判断として決めておく。

- **Permissions UI と参加者一覧からの kick** `0`
  > 継続提案（前回の「Editors / Eligible hosts / Denied の 3 リスト」）。x0105 で denied の HTTP は揃ったが、Dash の kick は sub 手入力で「Participant list later.」（`dash/room.rs` L273）。Presence の参加者表から選べるようにし、同じ画面に editor_subs / eligible_host_subs / denied_subs を並べると Resonite の Permissions パネル相当になる。

- **active host によるセッション追い出し（永続 kick とは別レーン）** `0`
  > 当日メモ §5.1 の二層 kick のうち「セッションからの追い出し」。host は計算を握っているので、`host_control` 署名レーンで「この sub の Intent を捨て、Presence から外す」を出せば、owner でない host でも荒らしをその場で止められる。`denied_subs` は触らせない（メモの線引きどおり）。

- **Room 鍵の push 型 epoch ヒント**（継続） `0`
  > kick と relation 回転が durable になったので、残る遅延は client の epoch probe 間隔だけになった。署名付きの「epoch が進んだ」ヒントを Zenoh で流せば、kick の効きが 1 往復で済む。

- **署名付き HostDelegation、S2S 連合・World 一覧交換・`alchemy-node-info.json`（目標・継続）** `0`

### auth-server

- **relation outbox の滞留メトリクス** `0`
  > `attempts` と `last_error` は行にあるので、`pending` 件数・最古の `next_attempt_at`・最大 `attempts` を loopback Prometheus に出すと、world 側の長時間停止を運用者が気づける。Dispatcher のタイマー修正（weaknesses）と同じ PR に入れると検証もしやすい。

### assets-server

- **読み取り系（`GET /blobs/:blake3`・`drive/*`）にも緩い rate limit** `0`
  > x00d9 は重い書き込みに絞った正しい初手。`drive/put_back`（save_prefab）は書き込みで、`GET /blobs` は s3 時に署名 URL を発行するので、ここにも高めの上限を置くと、漏えい JWT による署名 URL の大量発行や Port の BLAKE3 照合連打を抑えられる。

- **Origin Cert の鍵履歴（`kid` で退役鍵を引く）、Spatial VCS の clone / fetch / fork（継続）** `0`

---

## 共通契約層

### protocol/ ・ client/shared-sim

- **SceneStore の性質テスト（シード固定のランダム op 列）** `0`
  > Property 単位 LWW・循環拒否・時計ドリフト拒否・TRASH GC は、例示テストより「任意の op 列を任意順で適用しても、同じ op 集合なら収束する／親鎖に循環が生じない／Reject は状態を変えない」という不変条件で縛るのが向く。proptest は新規依存なので、まず手書きの xorshift で op 列を生成するテストから始めればよい。

- **`op_chain_hash` を EditCommit に載せ、通報時の証拠チェーンにする** `0`
  > 当日メモ §6-3 の方向転換に沿う。host 署名済みの tip と op_chain を client が保存しておけば、悪意 host の「言った言わない」を world に通報する材料になる。Verifier ではなくモデレーションの道具として位置付ける。

- **EpochSheet の引退計画と SimArena の Ring3 正本化** `0`
  > weaknesses（保守性）の解消そのものではなく、その先。SimArena を正本にできれば、f32 3 面の Published をそのまま GPU へ上げる経路（`interp.wgsl` の実ディスパッチ・継続提案）と自然につながる。

- **LBVH の Karras 並列構築（継続）、Dual-AST Kernel・audio / tracking / client_info proto（目標）** `0`

---

## ホストユーザー端末

### client/host-server ・ client/app

- **計画的ホスト交代の make-before-break 化** `0`
  > 当日メモ（`host-handover-no-rejoin.md` §4-5）が阻害点を 5 つ正確に挙げている: 旧 host を先に止める・`planned_handover` 起動を使っていない・nominate で dormant になる・generation 上昇で `reset_for_host_generation` が世界を空にする・10 秒 stall で Dash を強制で開く。前回提案した「`sim_state` を HostSupervisor の planned handover に配線」はこの中の 1 つで、残り 4 つと一緒に 1 本のスライス列にすると「誰も再入室しないホスト交代」が成立する。

- **client 側のミュート・ブロック** `0`
  > 当日メモ §5.2 のとおり、嫌がらせ（音声・アバター）は host 検疫では防げない。host / owner に依存しない自衛として、sub 単位で描画と音声を止める local 設定を持つ。VRChat の Block / Mute と同じ位置付け。

- **システム UI 非偽装（Dash・Leave・ログイン）の保証を client.md の保証表に明文化** `0`
  > 当日メモ §5.3 の「保証する」4 項目を、client の保証表と回帰テスト（host 由来の名前でシステム UI 表示名を上書きできない、等）に落とす。XR キーボードの前景確認（weaknesses）もこの表の 1 行になる。

- **`interp.wgsl` の実ディスパッチ、host の dual-publish 停止、Wake-on-Join・貸し出し host プール・OSC Device Input Edge・LOD ビルダー・空間オーディオ（継続・目標）** `0`

- **Windows 配布物のコード署名と自動更新（継続）** `0`
  > `windows` crate で IMM / TSF / `SendInput` を使うようになり、未署名バイナリがキー注入を行う構図になった。SmartScreen と EDR の誤検知を避ける意味でも署名の価値が上がっている。

---

## 転送・公開エッジ

### relay-server / relay-agent / edge

- **mTLS 証明書を部屋に束縛（SAN に room_id / L7 プロキシ）（継続）** `0`

- **マルチテナント名前空間・CCU / 帯域 QoS（目標）** `0`

---

## Optional Profile

- **BillingProvider / market-server（目標・BSL-1.1）** `0`
  > ディレクトリ未設置。当日メモの B 案で「ルーム外へ波及する操作（所有権移動・付与・将来の課金）は world が検証」と線が引けたので、market 導入時の検証責務が明確になった。導入時は直下に BSL-1.1 の `LICENSE` を置く。

---

## 横断

### テスト戦略・DX

- **ローカル CI のステップ時間と初回失敗を記録（継続）** `0`
  > 当日の auth / world 初回失敗のように「並行して何が動いていたか」で結果が変わる事象は、`target/ci-report.json` にステップ時間・失敗ステップ・実行中コンテナ一覧を残すと、再現と原因切り分けが速くなる。

- **packed revision / overlay CAS のプロパティベーステスト（継続）** `0`

### プロジェクト全体設計

- **当日メモ 2 本の「三層の保証」と「ホスト交代の保証表」を trust-boundary / client.md / world-server.md の正本へ昇格** `0`
  > メモ自身が「正本ではない」と明記している。スライス化の前でも、保証する / しない表だけ先に正本へ移すと、以降のスライスの完了条件（trust-boundary の該当行）が新方針に揃う。
