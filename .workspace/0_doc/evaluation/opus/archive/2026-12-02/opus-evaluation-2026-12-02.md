# Alchemy — 総合評価レポート（第1評価者 Claude Opus 5.5 / 2026-12-02）

> 評価対象: `main` HEAD `1e4937e`（Merge PR #377 `docs/host-trust-handover-redesign`）
> 前回（自系統）: `57ca452`（2026-11-18）→ 今回まで **206 コミット**（x00d7〜x010c のスライス + #305〜#330 の不具合修正）、402 ファイル・+51.1k / -10.1k 行
> 詳細: [weaknesses](opus-specific-weaknesses-2026-12-02.md) · [strengths](opus-specific-strengths-2026-12-02.md) · [proposals](opus-specific-proposals-2026-12-02.md)
> 回帰の起点: [まとめ弱点 2026-11-18](../archive/2026-11-18/specific-weaknesses-2026-11-18.md) · [改善計画 2026-11-18](../archive/2026-11-18/improvement-plan-2026-11-18.md) · [自系統 2026-11-18](archive/2026-11-18/opus-specific-weaknesses-2026-11-18.md)
> 第2評価者（`gpt/`）の文書と当日まとめは参照していない。改善計画の「完了」注記は信じず、全判定を当日コードの再読で行った。

## 総合点

| 項目 | 点 |
|:---|---:|
| プラス合計 | **+504** |
| マイナス合計 | **-12** |
| **正味** | **+492** |

> 前回は +467 / -15 = +452。プラスの増分 +37 は、x00d7〜x010c の新規分（relation outbox・kick 拒否リスト・assets RL・LBVH O(n)+refit・Scene Store・Sim Arena・ui-core / ui-text・cell keyframe・新ワイヤ E2E 等）と、当日メモでの信頼境界の引き直し。継続項目は据え置き、再加点していない。マイナスは前回 15 点分がすべて閉じるか部分解消し、新たに 12 点分を見つけた。最大は **XR 仮想キーボードがパスワードを前景確認なしに `SendInput` で注入する**（-3）と、**relation outbox の Dispatcher が kick のたびにポーリング連鎖を増やす**（-2）。

---

## 観点別スコア

| ブロック | 観点 | + | - | 正味 | 前回正味 |
|:---|:---|---:|---:|---:|---:|
| 運営側コア | auth-server | +29 | -2 | **+27** | +27 |
| 運営側コア | assets-server | +43 | 0 | **+43** | +39 |
| 運営側コア | world-server | +74 | -1 | **+73** | +67 |
| 共通契約 | protocol/ | +49 | 0 | **+49** | +48 |
| 共通契約 | client/shared-sim | +21 | 0 | **+21** | +8 |
| ホスト端末 | client/host-server | +65 | -1 | **+64** | +59 |
| ホスト端末 | client/app（HostSupervisor 含む） | +74 | -4 | **+70** | +65 |
| ホスト端末 | launcher/ | — | — | **対象外（退役）** | 対象外 |
| 転送・エッジ | relay-server / edge / relay-agent | +26 | 0 | **+26** | +26 |
| 横断 | テスト戦略 | +37 | -1 | **+36** | +32 |
| 横断 | 可観測性 | +11 | 0 | **+11** | +10 |
| 横断 | エラーハンドリング | +9 | 0 | **+9** | +9 |
| 横断 | 変更容易性・保守性 | +14 | -1 | **+13** | +14 |
| 横断 | 開発者体験（DX） | +10 | -1 | **+9** | +9 |
| 横断 | セキュリティ・配布可能性 | +18 | 0 | **+18** | +18 |
| 横断 | プロジェクト全体設計 | +24 | -1 | **+23** | +21 |
| | **合計** | **+504** | **-12** | **+492** | **+452** |

Optional Profile（billing / market-server）はディレクトリ未設置のため評価対象外。`launcher/` は git 管理外で、責務は `client/app/src/host_supervisor.rs` で評価した。Proprietary（pgvector 検疫・Spot-Check 統計）は OSS ツリーに求めていない。

---

## 一言でいうと

前回の改善計画は、ほぼ書いたとおりにコードへ落ちた。social revoke は「全 unfollow で通知・mutate 前に 2 hop 上界で影響 owner を計算・同一 TX の outbox・world は成功後に `event_id` を記録」と、Transactional Outbox の教科書どおりに閉じた。kick は「拒否リスト + 鍵ローテを 1 回の CAS」で、Token 発行・takeover・handover の 4 か所が同じ述語を使う。LBVH は添字引きの O(n) 構築と、全葉を検証してから書く fail-closed の refit になった。assets は重い書き込み経路にだけ IP × `sub` の RL を掛け、push は body を読む前に同時 1 本を確保する。その上で、Kleppmann 型の循環拒否と未来時計拒否を持つ Scene Store、3 面 SoA の Sim Arena、Dash 非依存で wasm ビルドを CI で守る `ui-core` まで積んだ。当日のメモ 2 本で「host の計算正当性は検疫できない」「0 秒ホスト移譲は world の直列化と両立しない」と、目標のほうを安全原則に合わせて削ったのも、個人プロジェクトでは珍しい誠実さ。

一方で、穴は **新しく作った体験系の端** に出た。XR の公式仮想キーボードは、パスワード欄を含む全入力を OS IME 経由に回し、前景ウィンドウを確かめずに `SendInput` する。前景が他アプリなら、パスワードと Enter がそのまま打ち込まれる。auth の outbox は設計こそ正しいが、Dispatcher が kick のたびに 1 秒周期のタイマー連鎖を 1 本ずつ増やす。kick は再入室を止めたが、kick 対象が現在の host なら lease が残る。品質本線への移行で、状態表現が EpochSheet・SimArena・sim_pages・SceneStore の 4 系統に増え、SimArena はまだ毎 tick 写すだけになっている。

---

## 前回からの変化（回帰判定 A）

### まとめ 2026-11-18 のマイナス（11 行・採用 ≈ -18）

| # | 前回項目（点） | 判定 | 根拠（当日再読） |
|:---:|:---|:---|:---|
| 1 | social revoke 不完全（unfollow 発火・推移・outbox）（-3） | **closed** | `unfollow` は friendship の有無によらず outbox 行を同一 TX で挿入（`social.ex` L42-66）。影響 owner は mutate 前に a・b・双方の friends・followees（L227-241）。auth outbox は `FOR UPDATE SKIP LOCKED` + リース + バックオフ（`outbox.ex` L86-152、`dispatcher.ex`）。world は `affected_owner_subs` の social 部屋を回し、全成功後に `event_id` を記録（`room_key.ex` L360-420、`relation_events.ex`）。ただし Dispatcher のタイマー増殖を新規 -2 で別立て |
| 2 | kick 拒否リスト無し（-1） | **closed** | `denied_subs` + `kick_sub/3`（deny + rotate 1 CAS・`room_key.ex` L77-115）。Token 発行（`room_controller.ex` L277, L515-517）・takeover（`lease.ex` L392-400）・accept（L306-323）・nominate（L271-277）で拒否。client に kick 導線（`world_api.rs` L262-280・`dash/room.rs` L270-310）。active host の lease 残存は新規 -1 で別立て |
| 3 | LBVH 構築 O(n²)・毎サブステップ再構築（-2） | **closed** | `(morton, leaf_index)` で AABB を添字引き（`spatial.rs` L260-306）、2 回目以降は validate-then-write の refit（L343-420）、1 rebuild + (substeps−1) refit を冒頭に明記（L3-9） |
| 4 | assets に HTTP RL 無し（-2） | **closed** | `alchemy_rate_limit` path 依存（`mix.exs` L39）、`:rate_limited` パイプライン（`router.ex` L8-35）、blob / vcs / spawn_ticket の IP × sub（`plugs/rate_limit.ex` L59-97）、`PushGate`（`push_gate.ex`・`vcs_controller.ex` L51-88） |
| 5 | 既定 Epoch 経路の全 sheet clone（-2・まとめでは x0106 で closed 注記） | **closed** | `clone_columns_from` 容量再利用（`sim/epoch.rs` L856-861, L950-968、`xpbd.rs` L76-85）、`epoch_step_dt_hot_grow_bounded_after_warmup`（`sim/mod.rs` L529-544）。毎 tick の列 memcpy 自体は残るが確保は無い |
| 6 | 既定 cell 配信の回復手段無し（-1） | **closed** | host ≤1Hz keyframe（`publish/cell.rs` L27-28, L127-130、`publish/room.rs` L400-407）、client 定期 AOI prune（`bus/frame.rs` L426-436, L1292-1296） |
| 7 | 新ワイヤ経路 E2E 無し（-1） | **partial → -1** | Moore cell 正系・guest cell put 不達・guest `sim_state` 非受信・SpawnTicket 二重 claim は入った。残件: lod / edit 未検査、`check-wan-acl-e2e-coverage.sh` がどの CI 入口からも呼ばれない |
| 8 | `scene/save` RL 対象外（-1） | **closed** | `action_for` が `scene/save` を `:host_scene` に割り当て（`rate_limit.ex` L135-140） |
| 9 | overlay revision 時限式上限（-1） | **closed** | canonical advance で overlay rev を 0（`scene.ex` L8-9, L336, L890, L946-950）、packed は単調 |
| 10 | assets CI volume 状態依存（-1） | **closed** | CI 専用ボリューム + 先頭 `mix clean --deps`（`ci.sh` L242-255）。当日 assets は初回 PASS（249 tests）。同種の問題が auth / world に残る件は新規 -1（DX）で別立て |
| 11 | dash 肥大 / host 一枚岩 / 失敗する smoke / trust-boundary 欠行（-2 帯） | **partial → -1** | smoke 削除・trust-boundary 4 行（`trust-boundary.md` L52-53, L67-68）・`sim/` と `network_worker/publish/` 分割は closed。残件: `system_ui/mod.rs` 2525 → 3846 行、`desktop/mod.rs` 1809 → 2575 行、`dash/mod.rs` 3006 行 |

**集計（まとめ 11 行）: closed 9 / partial 2 / open 0 / superseded 0**

### 自系統 2026-11-18 のマイナス（13 件・-15）

| # | 前回項目 | 判定 | 根拠 |
|:---:|:---|:---|:---|
| 1 | assets HTTP RL 無し（-2） | closed | 上表 #4 |
| 2 | kick が鍵ローテのみ・通知再試行なし（-1） | closed | 上表 #1・#2 |
| 3 | `scene/save` RL 抜け（-1） | closed | 上表 #8 |
| 4 | overlay revision 上限（-1） | closed | 上表 #9 |
| 5 | LBVH O(n²)（-2） | closed | 上表 #3 |
| 6 | 既定経路の clone 3 回と一時確保（-1） | closed | 上表 #5 |
| 7 | `sim.rs` / `network_worker.rs` 一枚岩（-1） | closed | `sim/mod.rs` 2413 行（L510 以降テスト）、`network_worker/mod.rs` 1752 行（L352 以降テスト）+ `publish/{room,cell,lod,coalesce}` |
| 8 | `dash.rs` 肥大（-1） | **partial** | 上表 #11（-1 で残置・対象を system_ui / desktop に拡大） |
| 9 | cell 配信の回復無し（-1） | closed | 上表 #6 |
| 10 | assets ローカル CI 初回失敗（-1） | closed | 上表 #10 |
| 11 | 新ワイヤ E2E 無し（-1） | **partial** | 上表 #7（-1 で残置） |
| 12 | README の必ず失敗する smoke（-1） | closed | `.scripts/smoke-rapier-host.sh` 不在、README L111-121 に案内無し |
| 13 | trust-boundary に edit / sim_state / SpawnTicket / VCS 行無し（-1） | closed | `trust-boundary.md` L52-53, L67-68。kick / outbox 行の欠落は新規 -1 で別立て |

**集計（自系統 13 件）: closed 11 / partial 2 / open 0 / superseded 0**

### improvement-plan 2026-11-18 の「完了」注記の当日確認

| ID | 計画上の状態 | 当日確認 |
|:---|:---|:---|
| P0-1 social revoke 完了 | （記載なし・x00d7 で実装） | **確認**（Dispatcher のタイマー増殖は計画の完了条件外の新規バグ） |
| P0-2 LBVH O(n) + refit | 完了（x00d8） | **確認** |
| P0-3 assets HTTP RL | （記載なし・x00d9 で実装） | **確認** |
| P1-1 Epoch clone 削減 | 完了（x0106） | **確認** |
| P1-2 kick 拒否リスト | 完了（x0105） | **確認**（完了条件「public で kick 後に新 Token が 403」は満たす。active host の lease は条件外） |
| P1-3 cell 配信回復 | 完了（x0107） | **確認** |
| P1-4 新ワイヤ E2E | 完了（x0108） | **partial**。「ACL 突合」はスクリプトとして存在し手動では通るが CI 未配線、lod / edit 検査無し |
| P2-1 scene/save RL | 完了 | **確認** |
| P2-2 overlay revision | 完了（x0109） | **確認** |
| P2-3 assets CI volume | 完了（x010b） | **確認**（assets のみ。auth / world に横展開されていない） |
| P2-4 dash / sim / network 分割 | 完了（x010c） | **partial**。host 側は確認、client/app は肥大が別ファイルへ移った |
| P2-5 smoke 削除 | 完了 | **確認** |
| P2-6 trust-boundary 4 行 | 完了（x010a） | **確認**（同期間の kick / outbox 行は漏れ） |

計画書の 13 項目のうち、計画どおり閉じていたのは 11 件、残件ありが 2 件。いずれも「計画した範囲は実装したが周辺が残る」型で、計画書の記述が虚偽という意味ではない。

---

## 当日の重大度上位マイナス（トップ 5）

1. **XR の公式仮想キーボードが、パスワードを含む全入力を前景ウィンドウ未確認のまま `SendInput` で注入する** `-3`（新規・client/app）
2. **relation outbox の Dispatcher が `kick/0` のたびに 1 秒周期のポーリング連鎖を 1 本ずつ増やし、DB 負荷がソーシャル操作の累計に比例して増える** `-2`（新規・auth）
3. **kick 対象が active host なら lease / claim が残り、最長約 10 分「誰もホストできない」部屋になる** `-1`（新規・world）
4. **新ワイヤ E2E は lod / edit 未検査で、ACL 突合スクリプトが CI に配線されていない** `-1`（部分解消・テスト）
5. **状態表現が 4 系統（EpochSheet・SimArena・sim_pages・SceneStore）に増え、SimArena は毎 tick 写すだけでまだ正本ではない** `-1`（新規・保守性）

次点: live despawn 失敗時の SceneStore / 物理のずれ（-1）、`system_ui/mod.rs` / `desktop/mod.rs` の再肥大（-1）、auth / world のローカル CI が開発用ボリュームを共有して初回 FAIL（-1）、trust-boundary の kick / outbox 行欠落（-1）。

---

## ローカル CI / テスト実行結果（2026-12-02・Windows 11 ネイティブ + Git Bash + Docker Desktop 29.8.2）

コマンド: `./.scripts/ci.sh all`（Git Bash）→ 失敗ステップのみ `./.scripts/ci.sh auth` → `./.scripts/ci.sh world` を**順次**再実行

| ステップ | 結果 | 備考 |
|:---|:---|:---|
| client `cargo fmt --check` / `clippy -D warnings` / `cargo deny` / build | PASS | |
| client `cargo test --workspace` | PASS | **1113 tests**（前回 708）。app 503・host-server 295・shared-sim 236（+2 ignored）・trust 21・ui-core 18・ui-text 17・zenoh-connect 15・vcs-store 7・e2e-probe 1 |
| relay-agent fmt / clippy / deny / build / test | PASS | 32 tests |
| protocol `cargo test` | PASS | 125 tests |
| protoc schema compile | PASS | |
| auth（Docker：deps.get / hex.audit / format / compile -Werror / credo --strict / test） | **FAIL（初回）→ 順次再実行 PASS** | 初回は deps コンパイルで `phoenix_live_view`: `module Phoenix.Channel is not loaded`。同時刻に別コンテナ（`auth-server-auth-run-*`・`mix deps.clean …`）が同じ `auth_deps` ボリュームを操作していたことを `docker ps` で確認。単独再実行で **143 tests, 0 failures** |
| world（Docker：同上） | **FAIL（初回）→ 順次再実行 PASS** | 初回は `AshSqlite.DataLayer: The task "ecto.create" could not be found`。開発用 `world-server-world-1` と `world_deps` / `world_build` を共有。単独再実行で **250 tests, 0 failures** |
| assets（Docker：`mix clean --deps` 込み） | PASS（初回） | **249 tests, 0 failures**（前回は初回 FAIL） |
| shared/alchemy_*（Docker） | PASS | auth_client 18 / client_ip 5 / rate_limit 7 |
| prod compose config | PASS | |
| `check-wan-acl-e2e-coverage.sh`（手動） | PASS | CI 入口からは呼ばれていない（weaknesses -1） |
| **RESULT（初回）** | **FAILED（auth / world）** | 順次再実行で全緑相当 |

auth / world の初回失敗は、別プロセスが同時に同じ名前付きボリュームを触ったことが引き金で、テスト本体の不具合ではない。ただし assets で直した「CI 専用ボリューム」が auth / world に横展開されていないことが構造的な原因なので、フレーク扱いにせず DX -1 とした。

実行しなかったもの（環境制約）:

- `make ci-e2e`（ヘルメティック Compose E2E）と WAN host E2E：スタック起動と Linux ランナー前提の長時間ジョブのため未実行。スクリプトと e2e-probe / trust-probe のコードを静的に読んだ。
- `make ci-fuzz`、`shared-sim-android-check`、`ui-core-wasm-check`、`forbid-unsafe-roots`：GitHub Actions 側のジョブ。定義のみ確認。
- GitHub Actions の実行結果：`gh` が未認証のため取得できず。
- XR 実機（OpenXR ランタイム）での手動確認。XR キーボードの `SendInput` 問題はコードの読みからの判定で、実機再現はしていない。

---

## git の状態

- HEAD: `1e4937e`（Merge PR #377）
- 前回 `57ca452` から 206 コミット。主な流れ:
  - x00d7〜x00d9：social revoke 完了（outbox）、LBVH O(n) + refit、assets HTTP RL + PushGate
  - x00da〜x00e9：品質本線の切り替え（Scene Store × Sim Arena）— Sim Arena 骨格・Carry-Over・publish 接続、SceneStore の SparseSet / LWW / 循環拒否 / SimPatch、LiveEditLedger ファサード、Undo、SoftLease、TRASH、3 層 ID、op_chain、PendingLocalOps、`mvcc/` → `sim_pages/` 改称、AvatarRig XPBD、RigidSolver 境界
  - x00ea〜x00f5：体感・編集体験（レーザー表示ゲート・TELEPORT GPU snap・ガラス・Static MSDF・Depth Bucket・bitmask edge・Inspector SetField・SoftLease 表示・ドラッグ揮発 Commit・XR ビーム平滑）
  - x00f6〜x0104：Dash UI 土台（`ui-core` / `ui-text` 新設・インスタンス描画・Desktop hit / IME・ページ view 移植・CJK Tier2・context radial・公式仮想キーボード・XR IME 候補ブリッジ・Spatial Lens view・LOD1 bake）
  - #305〜#330：手動 QA 由来の修正（overlay spawn 再封緘・Grab の視線追従・pause 後の publish 回復・Manifest GET 待ち・Host Token と active の分離・空 JWKS の能動リトライ・空 identifier 401・入室待ち UI・マウス感度・Dash 開時 FPS 等）
  - x0105〜x010c：改善計画 P1 / P2（kick 拒否リスト・Epoch clone 削減・cell 回復・新ワイヤ E2E・overlay revision・trust-boundary・assets CI・dash / sim / network 分割）
  - 当日：host Spot-Check 断念と「再入室なし」ホスト交代の方針メモ
- 差分規模: client 5 クレート（app / host-server / shared-sim / ui-core / ui-text）+39.0k / -9.3k、サービス・relay・shared +3.9k / -0.5k、protocol +0.1k
- 新規依存（いずれも Cargo.toml に人の承認日つき）: `ttf-parser`・`fdsm`・`fdsm-ttf-parser`（2026-11-29）、`cosmic-text`・`etagere`（2026-11-30）、`windows`（2026-12-01）
- 作業ツリー: 前回評価文書のアーカイブ移動のみ未コミット。本評価では評価文書以外を変更していない（CI ログは `target/eval-2026-12-02/` に出力）。

---

## 技術評価層の所見（ブロック別講評）

### auth-server（+29 / -2）

outbox の設計は Transactional Outbox の定石を外していない。同一 TX 挿入・行ロック付き claim・リース・バックオフ・配送済み purge・相手側の冪等消費まで揃い、前回最大の欠陥を「書いたら閉じた」ではなく本当に閉じた。惜しいのは配送プロセスのタイマー管理で、kick と周期 tick を同じメッセージにしたために連鎖が増える。修正は数行で済む。

### assets-server（+43 / 0）

RL を「重い書き込みだけ」に絞り、push は body を読む前に断る、と入口制御の勘所を押さえた。前回唯一の弱点が閉じ、当日マイナスなし。ローカル CI も初回から通った。

### world-server（+74 / -1）

kick の拒否リストは 1 回の CAS で deny と鍵ローテを行い、4 つの入口が同じ述語を使う。overlay revision の時限式上限は packed の単調性を崩さずに外した。relation の冪等消費も「成功後にだけ記録」と非対称を正しく選んでいる。残るのは kick 対象が現在の host だった場合の lease で、当日メモでも未実装と自覚されている。

### protocol（+49 / 0）

変化は小さく、POS の SetField と SoftLease の reject / 表示を、pin を上げるべき範囲と上げなくてよい範囲を区別して足した。引き続き最も安定した層。

### client/shared-sim（+21 / 0）

最も伸びたブロック。前回 -3 の 2 件（LBVH・clone）が閉じ、Scene Store（Kleppmann 型循環拒否・未来時計拒否・深さ上限）と Sim Arena（3 面 SoA・dirty 行だけの Carry-Over・TELEPORT 寿命の構造的限定）という、品質本線の中核部品が質の高い形で入った。課題は部品ではなく移行の進め方で、正本がどれかを保守性の観点で -1 とした。

### client/host-server（+65 / -1）

live edit を SceneStore のファサードにして第 2 のコピーを消し、SoftLease の「判定は延長しない・取得は成功後だけ」という順序まで詰めた。cell の回復は ≤1Hz keyframe と純関数の差分計画で、Spatial Interest の中核がテスト可能になった。despawn の失敗だけが、この丁寧なロールバック規律の例外として残っている。

### client/app（+74 / -4）

`ui-core` / `ui-text` の切り出しは層間インターフェース原則の模範で、Web 展開の前提（wasm32）を CI ゲートにしたのも良い。一方、XR の IME ブリッジは「OS の IME を使えば CJK が楽に入る」という体験上の利点を優先し、`SendInput` の宛先が保証されないという OS の性質を、パスワード欄にまで適用してしまった。体験系の新機能が増えたぶん、`system_ui/mod.rs` と `desktop/mod.rs` が膨らみ、入力経路の判断が 2 ファイルに散っている。

### relay-server / relay-agent / edge（+26 / 0）

変更なし・当日マイナスなし。

### 横断

- **テスト**: client 1113・world 250・assets 249・auth 143・protocol 125・relay 32。x0108 で既定本線の E2E が入った。残るのは lod / edit と、ACL 突合スクリプトの CI 配線。
- **可観測性**: host の周期ログに cell / lod の ok / fail / skip が並び、soft-fail 経路の劣化が見えるようになった。
- **エラーハンドリング**: 前回水準を維持。
- **保守性**: 非保証欄の正直さは健在で、当日の弱点 4 件はその欄から見つかった。ただし移行期の並走（4 系統の状態表現・配線待ちの骨格）が増え、「どれが正本か」を読むコストが上がった。
- **DX**: assets の CI は直ったが、同じ直し方が auth / world に横展開されていない。
- **セキュリティ**: 既存の信頼チェーンは維持。新しい漏えい面は client/app の XR キーボードで計上した。
- **全体設計**: 当日メモ 2 本で、Spot-Check と 0 秒移譲という「盛った目標」を、実装の安全原則（署名は出所しか証明しない・world が交代を直列化する）に合わせて下ろした。目標と実装のずれを、評価で指摘される前に自分で畳んだ点を評価する。

---

## 同種 OSS との比較

| 軸 | 比較対象 | 所見 |
|:---|:---|:---|
| 信頼モデル | Resonite（ユーザー host 権威）/ VRChat（owner client 権威） | 当日メモの B 案で、ライブは host 信頼・ルーム外への波及は world 検証、という両者の実態と同じ線に明示的に並んだ。署名による出所追跡と永続化境界の検証は両者より厳密 |
| モデレーション | VRChat のインスタンス ban / Matrix の ban + MLS Remove | 拒否リスト + 鍵ローテ 1 CAS で、public 部屋でも Remove 相当が成立した。active host の即時降格・参加者一覧からの kick・client 側の Block / Mute はまだ無い |
| S2S 通知 | Transactional Outbox（Debezium / 各種 outbox ライブラリ） | 同一 TX・SKIP LOCKED・リース・冪等消費まで定石どおり。配送ループのタイマー管理だけが一般的な実装に劣る |
| 物理 / 空間索引 | Rapier（parry の BVH）/ avian | O(n) rebuild + refit 分離で parry と同じ形に並んだ。Karras 並列構築・増分更新はまだ |
| 編集の一貫性 | Kleppmann の Move 付き木 CRDT / Resonite の Slot ツリー | 循環拒否・Property LWW・未来時計拒否・深さ上限を host 直列化前提で小さく実装。Undo の適用と StableUuid 経路は未配線 |
| UI 基盤 | egui / Bevy UI | 規模は小さいが、決定的 view と色解決の分離・wasm ゲート・MSDF 同梱 + CJK 動的アトラスの層分けは筋が良い。IME 統合は OS 注入に頼っており、egui / winit の「アプリ内 IME 受け口」方式より安全性で劣る |
| 配信 | Unreal Replication Graph | cell keyframe と定期 prune で、関連性再評価に当たる回復網が入った |
| 流量制御 | Phoenix + Hammer 等の一般構成 | auth / world / assets の 3 サービスが操作別・主体別の RL を持つようになった。一般水準以上 |

---

## 次の一手（第1評価者の推奨順）

1. **XR キーボードの注入前に `GetForegroundWindow()` を確認し、パスワード欄は IME を通さず直接書く**。前景不一致時は注入を捨てて UI に知らせる。修正量は小さく、資格情報の漏えい面を閉じる。
2. **Dispatcher の kick を別メッセージにし、周期タイマーを 1 本に固定する**。同じ PR で outbox の滞留メトリクスを出す。
3. **kick 対象が active host のとき、同じ CAS で lease / claim をクリアし、`renew_host_lease/2` にも denied 判定を入れる**。
4. **ACL 突合スクリプトを `e2e-compose.yml` に配線し、lod 購読と guest edit の正系 / 否定系を trust-probe に足す**。同時に auth / world のローカル CI を CI 専用ボリュームに揃える。
5. 品質本線: EpochSheet の引退条件と sim_pages の削除期日を決め、SimArena を Ring3 正本にするスライスを先に切る。live despawn のロールバックを Reparent と同じ規律に揃える。`system_ui/mod.rs` から入力経路（keyboard sink / IME / focus）を切り出す。trust-boundary に kick / outbox 行と当日メモの三層表を反映する。

---

## 評価の前提

- 旧 Elixir 権威実行前提は使っていない。
- 目標のみの機能（verifier 統計・billing / market・Dual-AST Kernel / OSC・Wake-on-Join・計画的ホスト交代の make-before-break・Undo 適用・StableUuid 経路等）は減点せず提案または対象外とした。非保証欄に明記されていても、**既定経路で走る性質**（despawn 失敗時のずれ・SimArena の毎 tick 写し・kick 後の active host lease）は減点対象にした。
- 当日メモ 2 本は「正本ではない」作業メモだが、overview の修正を伴う方針決定として全体設計で評価した。コードは未着手のため加点は +2 に留めた。
- 第2評価者の文書と当日まとめは読んでいない。改善計画の「完了」注記は参照のみで、判定はすべて当日コードの再読に基づく。
- auth / world の初回失敗は、別プロセスの並行実行が引き金と確認したうえで、CI 専用ボリュームの未横展開という構造的原因に対して -1 を付けた。テスト本体の失敗は 0 件。
