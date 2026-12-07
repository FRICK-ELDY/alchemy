# Alchemy — マイナス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-02）

> 評価対象コミット: `1e4937e`（main・PR #377 直後）。前回（自系統）`57ca452` から 206 コミット（x00d7〜x010c のスライス + #305〜#330 の不具合修正）。
> 全項目は当日コードを直接読んで確認した。第2評価者（`gpt/`）の文書と当日まとめは参照していない。
> 改善計画（`archive/2026-11-18/improvement-plan-2026-11-18.md`）の「完了」注記は信じず、対象ファイルを読み直して判定した。
> 前回からの継続項目には「継続」、一部解消は「部分解消」、今回新たに見つけたものには「新規」と付記する。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

| ブロック | 観点 | 小計 |
|:---|:---|---:|
| 運営側コア | auth-server | -2 |
| 運営側コア | assets-server | 0 |
| 運営側コア | world-server | -1 |
| 共通契約 | protocol/ | 0 |
| 共通契約 | client/shared-sim | 0 |
| ホスト端末 | client/host-server | -1 |
| ホスト端末 | client/app（HostSupervisor 含む） | -4 |
| ホスト端末 | launcher/ | 対象外（退役） |
| 転送・エッジ | relay-server / edge / relay-agent | 0 |
| 横断 | テスト戦略 | -1 |
| 横断 | 可観測性 | 0 |
| 横断 | エラーハンドリング | 0 |
| 横断 | 変更容易性・保守性 | -1 |
| 横断 | 開発者体験（DX） | -1 |
| 横断 | セキュリティ・配布可能性 | 0（XR キーボードの漏えいは client/app で計上） |
| 横断 | プロジェクト全体設計 | -1 |
| | **合計** | **-12** |

---

## 技術評価層 — 運営側コア

### auth-server

- **relation outbox の Dispatcher が、`kick/0` が呼ばれるたびに 1 秒周期のポーリング連鎖を 1 本ずつ増やす（新規）** `-2`
  > x00d7 で入った durable outbox 自体は良い設計（strengths 参照）。問題は配送側 `Auth.WorldNotify.Dispatcher` のタイマー管理にある。`init/1` が `schedule(interval)` で最初の `:drain` を予約し（`dispatcher.ex` L48-50）、`handle_info(:drain, …)` は drain のあとに**無条件で** `schedule(state.interval_ms)` を呼ぶ（L61-64）。一方、social の TX コミット直後に呼ばれる `kick/0` は同じ `:drain` メッセージを `send(pid, :drain)` で直接送る（L29-32）。
  > そのため、kick で届いた `:drain` も処理後に新しいタイマーを予約し、もとの周期タイマーと並んで**別の永続的な 1 秒周期の連鎖**ができる。unfollow / unfriend が N 回あれば、プロセスを再起動するまで毎秒 N+1 回 `Outbox.claim_due/1`（`FOR UPDATE SKIP LOCKED` 付きの TX・`outbox.ex` L86-124）が走る。アイドル時の DB 負荷がソーシャル操作の累計に比例して増え続ける、典型的な「kick と tick を同じメッセージにした」バグ。テスト（`world_notify_test.exs` L179, L189）は `drain_now/0` の同期呼び出しだけを確かめていて、タイマー本数は見ていない。
  > 再起動で消える・個人運営の規模では表面化しにくい、という理由で -3 ではなく -2 とするが、放置すると常設サーバーほど確実に効いてくる。
  > 改善方針: kick 用には別メッセージ（`:kick`）を使い、周期タイマーだけが `schedule/1` する。あるいは `Process.send_after` の ref を state に持ち、再予約前に `Process.cancel_timer/1` する。テストで「kick を 100 回打っても `:sys.get_state` 上のタイマーは 1 本」を固定する。
  > 対象ファイル: `auth-server/lib/auth/world_notify/dispatcher.ex`（L29-34, L48-70）

### assets-server

（当日の新規マイナスなし。前回 -2 の「HTTP レート制限が一つも無い」は x00d9 で closed。）

### world-server

- **owner が kick しても、対象が現在の active host なら lease / claim が残り、最大で Token TTL + lease TTL（既定 5 分 + 5 分）部屋を握り続けられる（新規）** `-1`
  > x0105 の拒否リストは Token 発行（`room_controller.ex` L277, L515-517）・takeover（`lease.ex` L392-400）・handover accept / nominate（L271-277, L306-323）の 4 箇所を正しく塞いだ。しかし host の heartbeat / seal / scene write が通る `renew_host_lease/2`（`lease.ex` L146-173）と `activate_as_host/2` は `RoomKey.denied?/2` を見ない。kick された host は手元の host Room Token（`room_token_ttl_seconds: 300`・`config.exs` L11）が切れるまで lease を延長し続けられ、その後も lease（`host_lease_ttl_seconds: 300`・L13）が失効するまで他の誰も takeover できない。鍵は回るので新 epoch の参加者とは通信できず、**部屋は最長 10 分ほど「誰もホストできない」状態**になる。
  > 非保証欄（`world-server.md` L26「`active_host_sub` の lease/claim 即時クリア」）と当日のメモ（`host-verifier-abandon-redesign.md` §5.2「lease / claim の即時解除が未実装」）に正直に書かれているので -1 に留める。ただし当日メモ自身が「悪意ある host（owner 以外）→ owner が kick して host を降ろす」を回避手段の柱にしており、その柱がまだ立っていない。
  > 改善方針: `kick_sub/3` の CAS で `active_host_sub = target` なら `active_host_sub = NULL`・`state = 'dormant'`・lease クリア・overlay クリアを同じ UPDATE で行う。`renew_host_lease/2` にも denied 判定を入れ、「kick 直後の heartbeat は 403」の否定系を足す。
  > 対象ファイル: `world-server/lib/world/rooms/room_key.ex`（L77-115）, `world-server/lib/world/rooms/lease.ex`（L100-173）

---

## 技術評価層 — 共通契約層

### protocol/

（当日の新規マイナスなし。`PROTOCOL_PIN` は `0.25.0-x00f3`（`lib.rs` L83）。POS 系 SetField は加算的で、`decode_f64` が非有限値を拒否する（`edit_field.rs` L48-52）。）

### client/shared-sim

（当日の新規マイナスなし。前回 -2 の LBVH O(n²) と -1 の毎 tick clone は x00d8 / x0106 で closed。状態表現の増殖は「変更容易性・保守性」で計上。）

---

## 技術評価層 — ホストユーザー端末

### client/host-server

- **live despawn の失敗時に、すでに適用した scene / 物理行を戻さず、SceneStore と物理がずれたまま残る（新規）** `-1`
  > `live_edit.rs` は Reparent / SetField について「queue / barrier 失敗 → LIFO でロールバック、tip は巻き戻さない」をきちんと守っている（L11-16, L36-37）。ところが despawn だけは、モジュール冒頭の非保証に「HostLoop despawn `NoteLiveDespawn::Failed` rejects tip but does **not** restore already-applied scene/physics rows (sparse may stay live → rare SSoT skew until operator retry / Leave)」（L41-43）とある。つまり失敗時に EditCommit は reject されるのに、SceneStore 側は消えていない／物理側は消えている、という食い違いが既定経路で起こりうる。x00e0 の「Sparse SSoT は SceneStore、host に第 2 のコピーを持たない」という契約の例外が、最も壊れやすい破壊操作に残っている。
  > 頻度は低く、正直に書かれているので -1。
  > 改善方針: despawn も Reparent と同じく「sparse を先に仮適用 → 物理成功で確定 → 失敗で sparse を復元」の順に揃える。`NoteLiveDespawn::Failed` の否定系テストで「失敗後に SceneStore と EpochSheet の存在集合が一致」を固定する。
  > 対象ファイル: `client/host-server/src/live_edit.rs`（L36-46, L90 付近）, `client/host-server/src/host_loop.rs`

### client/app

- **XR の公式仮想キーボードは、パスワードを含む全入力を前景ウィンドウの確認なしに `SendInput` で OS へ注入する（新規）** `-3`
  > x0102 で XR 時の公式キーボード入力は、Active Focus へ直接書かずに OS IME 経由へ回すようになった。`SystemUi::apply_keyboard_event` は `vr_keyboard_enabled` のとき、**どのフィールドにフォーカスがあるかに関係なく**、文字・Space・Backspace・Enter をすべて `pending_ime_injects` に積む（`system_ui/mod.rs` L758-801）。ログイン画面のパスワード欄（`WidgetId::HomeFieldPassword`・L1538-1539）も例外ではない。
  > Desktop 側の `poll_ime_bridge` はこれを取り出し、`window.focus_window()` を呼んだ直後に `ime_bridge_win::inject_key` → `SendInput` で仮想キーを送る（`surface/desktop/mod.rs` L634-713、`ime_bridge_win.rs` L341-391, L412-446）。コメント自身が「Windows focus activation is asynchronous」「best-effort」（L659-660）と認め、モジュールの非保証にも「focus steals」（`ime_bridge_win.rs` L9）とある。`SendInput` は**その瞬間の前景ウィンドウ**に届くので、Windows の前景ロック規則で `focus_window()` が効かなかった場合（HMD 装着中は SteamVR や Discord が前景にあることが多い）、パスワードの平文と Enter が他のアプリに打ち込まれる。チャットアプリなら Enter でそのまま送信される。
  > 送信前に `GetForegroundWindow() == hwnd` を確かめる箇所は無く（`ime_bridge_win.rs` を `GetForegroundWindow` で検索して 0 件）、パスワード欄だけ IME を通さず直接書く分岐も無い。資格情報が想定外のプロセスへ流れる経路なので -3 とする。
  > 改善方針: (1) `SendInput` の直前に `GetForegroundWindow()` と companion の HWND を比べ、一致しなければ注入を捨てて UI に「フォーカスを取り戻してください」を出す。(2) パスワード欄（および今後の秘密入力欄）は IME 経路を使わず `on_text_input` で直接書く（IME 変換が不要な ASCII 欄だけでよい）。(3) 「前景が別 HWND のとき注入しない」を純関数に切り出してテストする。
  > 対象ファイル: `client/app/src/system_ui/mod.rs`（L755-830）, `client/app/src/surface/desktop/mod.rs`（L613-713）, `client/app/src/surface/desktop/ime_bridge_win.rs`（L340-446）

- **Dash を分割した一方で `system_ui/mod.rs` と `surface/desktop/mod.rs` が膨らみ、肥大が別ファイルへ移った（部分解消）** `-1`
  > 閉じた部分: x010c で旧 `dash.rs`（`57ca452` 時点 3981 行）は `system_ui/dash/{mod, worlds, room, …}.rs` に分かれ、host 側の `sim.rs` / `network_worker.rs` も分割された（host-server 節参照）。
  > 残件: 同じ期間に `system_ui/mod.rs` は 2525 → **3846 行**（本体は L2127 まで）、`surface/desktop/mod.rs` は 1809 → **2575 行**に増え、`system_ui/dash/mod.rs` も 3006 行（本体は L2287 まで）残る。Dash UI 土台（x00f7〜x0104）・IME ブリッジ・仮想キーボード・SoftLease 表示の配線が、新設した `ui-core` / `ui-text` ではなく既存の巨大モジュールに積み上がっている。上の SendInput の件も、IME 注入の判断が `system_ui/mod.rs` と `desktop/mod.rs` にまたがって散っていることが見落としの一因になっている。
  > 改善方針: `system_ui/{keyboard_sink, ime, focus}.rs` を切り出し、「どのフォーカス先に何を流すか」を 1 か所の純関数にする。`desktop/mod.rs` の IME ポーリングは `desktop/ime_flow.rs` に移す。
  > 対象ファイル: `client/app/src/system_ui/mod.rs`, `client/app/src/surface/desktop/mod.rs`, `client/app/src/system_ui/dash/mod.rs`

### launcher/

（git 管理外・評価対象外。）

---

## 技術評価層 — 転送・公開エッジ

### relay-server / edge / relay-agent

（当日の新規マイナスなし。）

---

## 横断評価層

### テスト戦略

- **新ワイヤ E2E は cell / sim_state / SpawnTicket まで入ったが、lod と edit は未検査で、ACL 突合スクリプトも CI に配線されていない（部分解消）** `-1`
  > 閉じた部分: e2e-probe が Moore 近傍の `frame_cell_key` を購読して封緘 frame を確かめ（`client/e2e-probe/src/main.rs` L534-548, L592-600）、WAN E2E は guest の cell put 不達・guest の `sim_state` 非受信を否定系に加え（`.scripts/smoke-compose-wan-e2e.sh` L266）、ヘルメティック E2E は SpawnTicket の二重 claim を 403 で確かめる（`smoke-compose-e2e.sh` L149 → `smoke-spawn-ticket-double-claim.sh`）。前回 -1 の中核（既定 client が購読しないキーだけを検査していた）は解消した。
  > 残件: (1) `…/frame/lod/*` と `…/edit` は ACL に明示されているのに、probe 側の検査が無い。`check-wan-acl-e2e-coverage.sh` も lod / edit については `need_acl` だけで `need_tag` が無い（L36-46）。edit は guest が put できる入口なので、WAN で「guest の EditProposal が host に届く／guest の EditCommit 偽装が client に捨てられる」は検査に値する。(2) そのスクリプト自体が `.scripts/ci.sh`・`Makefile`・`.github/workflows/*` のどこからも呼ばれていない（当日 grep で 0 件）。手動で実行すると通る（当日確認）が、ゲートとしては機能していない。またタグ文字列の grep なので、検査ロジックを消してもコメントが残れば通る。
  > 改善方針: `smoke-compose-wan-e2e.sh` の先頭か `e2e-compose.yml` の 1 ステップで突合スクリプトを走らせる。lod 購読の正系と、guest edit の到達／偽 Commit 破棄を trust-probe に足し、`need_tag` を追加する。
  > 対象ファイル: `.scripts/check-wan-acl-e2e-coverage.sh`, `.scripts/smoke-compose-wan-e2e.sh`, `client/trust/src/bin/trust-probe.rs`, `.github/workflows/e2e-compose.yml`

### 可観測性

（当日の新規マイナスなし。）

### エラーハンドリング

（当日の新規マイナスなし。despawn 失敗時のずれは host-server で計上。）

### 変更容易性・保守性

- **移行期の状態表現が 4 系統（EpochSheet・SimArena・sim_pages・SceneStore）に増え、SimArena は毎 tick 写すだけでまだ SSoT ではない（新規）** `-1`
  > 品質本線（`scene_store_sim_arena.md`）の切り替えで、host の 1 tick には「EpochSheet（f64・Ring3 の正本）→ `sync_dirty_sheet_to_arena_work` で SimArena（f32 の 3 面）へ写す → Carry-Over → publish → rotate」が入った（`sim/epoch.rs` L919-968）。コメントは「Arena f32 poses are never overlaid onto Ring3」と明言しており、SimArena の pose は今のところ**誰の正本でもない**。そこに凍結済みの `sim_pages`（旧 MVCC）と、構造の正本 `SceneStore` が並ぶ。さらに `WireToLocal`（「Host/SceneStore do **not** hold a WireToLocal yet」・`ids.rs` 冒頭）、記録だけして適用できない `SlotUndoStack`、tip 経路で fold されない `op_chain_hash`（`live_edit.rs` L8-10）、`RigidSolver` の Noop など、配線待ちの骨格も多い。
  > 未実装の目標そのものは減点しない。減点するのは、**既定経路で毎 tick 走る二重化**（Sheet → Arena の写しと、teleport / enabled の印付けを両方に打つ処理・L895-949）と、骨格が増えたことで「どれが正本か」を読み手が毎回確かめないといけない状態。Bevy の移行期（旧 renderer と新 renderer の並走）と同じく、期限を決めないと並走が常態化する。
  > 改善方針: `scene_store_sim_arena.md` に「EpochSheet を引退させる条件」と「sim_pages を削除する期日」を書き、SimArena を Ring3 正本にするスライスを先に切る。それまでは `sync_dirty_sheet_to_arena_work` のコストを tick 計測（#321）に別カウンタで出す。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs`（L850-980）, `client/shared-sim/src/sim_arena/mod.rs`, `client/shared-sim/src/ids.rs`, `client/host-server/src/live_edit.rs`

### 開発者体験（DX）

- **ローカル CI の auth / world が開発用 compose と同じ名前付きボリュームを使い、当日の初回は両方 FAIL した（新規・前回 assets 項の再発形）** `-1`
  > x010b で assets は CI 専用ボリューム（`alchemy-ci-assets-{deps,build}`）+ 先頭の `mix clean --deps` にした（`ci.sh` L242-255）。当日の assets は初回から 249 tests, 0 failures で通った。
  > しかし auth と world は `docker compose run` に追加の `-v` を付けておらず（`ci.sh` L81-83, L126-129）、compose 定義の `auth_deps` / `auth_build` / `world_deps` / `world_build`（各 `docker-compose.yml`）を、**常駐している開発用コンテナ（`auth-server-auth-1` 等・当日 23 時間稼働）と共有**している。当日の `ci.sh all` 初回は、auth が `phoenix_live_view` のコンパイルで `module Phoenix.Channel is not loaded`、world が `AshSqlite.DataLayer: The task "ecto.create" could not be found` で落ちた。直前に同じボリュームを別コンテナ（`mix deps.clean …` を実行中の `auth-server-auth-run-*`）が触っていたことを `docker ps` で確認しており、並行実行が引き金。その後 `ci.sh auth` / `ci.sh world` を順次再実行すると auth 143 tests・world 250 tests ともに 0 failures で通った。
  > 「ほかに何が動いているか」で結果が変わるローカル CI は、前回 assets で指摘した状態依存と同じ種類の問題。修正は assets で済んでいるのに、横展開されていない。
  > 改善方針: auth / world / shared も assets と同じく CI 専用の名前付きボリュームを `-v` で差し、`mix clean --deps` を先頭に置く。可能なら `ci.sh` 冒頭で同名ボリュームを使う実行中コンテナを検出して警告する。
  > 対象ファイル: `.scripts/ci.sh`（L72-130）, `auth-server/docker-compose.yml`, `world-server/docker-compose.yml`

### セキュリティ・配布可能性

（XR キーボードからの資格情報漏えい経路は client/app で -3 計上。それ以外の新規マイナスなし。）

### プロジェクト全体設計

- **trust-boundary.md に kick 拒否リストと relation outbox の行が無い（新規）** `-1`
  > x010a で edit / sim_state / SpawnTicket / VCS push の 4 行が入り（`trust-boundary.md` L52-53, L67-68）、スライス完了条件に「新しい HTTP 門番を足すときは trust-boundary の該当行」が常設された。前回 -1 はコード・文書とも閉じた。
  > ただし、同じ期間に入った新しい HTTP 門番 `POST …/kick`・`PUT …/denied`（x0105）と、auth → world の durable outbox / `event_id` 冪等消費（x00d7）は、trust-boundary を `kick|denied|outbox|relation` で検索して 0 件。world 行（L65）にも拒否リストの記述が無い。詳細は `world-server.md` L25-26, L83-84 に正しく書かれているので、横断の正本だけが漏れている。x0105 は x010a より先にマージされており、x010a の棚卸しで拾うべきだった。
  > 改善方針: world 行に「kick = owner のみ・deny + rotate 1 CAS・Token / takeover / handover で拒否・active host の lease は即時解除しない（非保証）」、auth 行に「relation outbox（同一 TX・再送・`event_id` 冪等）」を足す。当日メモ（`host-verifier-abandon-redesign.md` §6-6）の三層表を反映するときに同時に行うとよい。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`（L62-68）
