# Alchemy — マイナス点統合一覧（まとめ / 2026-12-12）

> 評価対象: `main` `460f83b`（#634 マージ直後）。第1評価者 [Opus 5.5](opus/opus-specific-weaknesses-2026-12-12.md)（-13）と第2評価者 [GPT-6.2 Sol](gpt/gpt-specific-weaknesses-2026-12-12.md)（-10）の独立評価を統合した。両者の union を採り、重みが割れた項目は根拠に基づき採用点を決めた。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| -1 | 改善余地あり。動作はするが設計・品質上の軽微な問題 |
| -2 | 重要な機能・設計の欠如。放置すると将来の拡張を阻害する |
| -3 | 設計上の明確な欠陥。バグ・クラッシュ・性能劣化を引き起こしうる |
| -4 | プロジェクトの価値命題を損なう重大な欠如。説明責任が果たせない |
| -5 | プロジェクトの根幹を揺るがす致命的な欠陥。存在しないに等しい |

---

## 技術評価層 — 運営側コア

### world-server

- **W3: S25 の「破壊的 Save 拒否」が件数しきい値で回避・誤拒否が容易であり、`World.Verifier.verify_ripple/3` を通らず保証表にも無い** `-2`（Opus -2 / GPT なし → 採用 -2）
  > `ensure_non_destructive_save/4` は「Save 前 2 件以上 → Save 後 0 件（spawn/duplicate なし）」のみ拒否するため、1 件残しやダミー 1 件追加で容易に回避でき、逆に所有者の意図的な全削除は拒否される。また `license-and-boundaries.mdc` が定める波及拡張点 `World.Verifier.verify_ripple/3` を経由せず `scene.ex` に直書きされており、`world-server.md` / `trust-boundary.md` にも記載が無い。
  > 対象ファイル: `world-server/lib/world/rooms/scene.ex:334-351`, `world-server/lib/world/verifier.ex:11-21`, `.workspace/0_doc/architecture/world-server.md`

- **W12: 通報証拠の遅延 PUT 後に DB まで同時喪失すると削除義務がログ止まり（前回 W2 の残件・partial）** `-1`（GPT -1 / Opus closed → 採用 -1）
  > ClipStore 単独障害は `voice_report_clip_tombstones`（CAS 付き）と purge で回復するようになった。残件は、行消失後に DB も同時利用不能になった場合に墓標 INSERT 自体が失敗し、削除義務がログにしか残らない点。PUT 前の事前記録または外部回収境界が望ましい。
  > 対象ファイル: `world-server/lib/world/moderation/voice_reports.ex:262-350,517-570`

## 技術評価層 — 共通契約層

### protocol/

- **W1: S24 の `RenderFrame.visual_overrides` 追加が `PROTOCOL_PIN` 未更新のまま署名互換を破壊** `-3`（GPT -3 / Opus なし → 採用 -3）
  > `RenderFrame` は署名前に Prost で再エンコードされ、受信側もデコード後の型で再エンコードして検証する。旧スキーマ受信側では新フィールドが脱落するため、`visual_overrides` を含む Frame の署名検証バイトが一致せず Frame ごと破棄される。にもかかわらず S23 と S24 で `PROTOCOL_PIN`（`alchemy-protocol/0.28.0-s562`）が同一のままであり、異版を入口で識別できない。署名は緩めず、PIN 更新またはドメイン・能力の版管理と異版ペア検証 CI が必要。
  > 対象ファイル: `protocol/proto/render_frame.proto:7-36`, `protocol/src/lib.rs:109,1038-1040`, `protocol/src/wire_crypto.rs:83-102`, `client/host-server/src/network_worker/publish/room.rs:227-267`, `client/app/src/bus/frame/mod.rs:217-231`

## 技術評価層 — ホストユーザー端末

### client/host-server

- **W4: snapshot queryable が問い合わせごとに `live_edit` ロック下で SceneStore 全量を構築・署名・封緘し、キャッシュもレート制限も無い** `-2`（Opus -2 / GPT なし → 採用 -2）
  > 入室時・Interest 進入・EditCommit 欠落検知のたびに、物理 tick（Dual-AST / SimPatch）と同じ `live_edit` Mutex を握ったまま SceneStore 全量を走査・署名・AEAD 封緘する。小リクエストからの増幅点でもあり、`session_pub` 単位の抑制が無い。`scene_rev` キーの封緘済みキャッシュと COW ロック外構築、トークンバケットが必要。
  > 対象ファイル: `client/host-server/src/main.rs:500-545`, `client/host-server/src/live_edit.rs:867-874`, `client/app/src/bus/frame/mod.rs:350-367,830,1107`

- **W7: 計画交代・CrashPromote の `op_chain_hash` 照合が本番で `None`、候補選択関数が未配線、Planned でバンドル解読失敗時に fail-open** `-1`（Opus -1 / GPT 注記 → 採用 -1）
  > `apply_planned_handover_bundle` / `apply_crash_scene_promotion` の本番呼び出しは期待 `op_chain_hash` に `None` を渡し、`select_best_crash_scene_candidate` は `allow(dead_code)` で未配線。さらに Planned で `from_sim_state_wire` が `None` を返すと復元を省いて起動継続する fail-open 分岐がある。
  > 対象ファイル: `client/host-server/src/main.rs:1449-1494`, `client/host-server/src/sim_state.rs:532-580,624-660`

- **W13: オーバーレイ脱スポーン再取得の打切り後に未収束の追跡がログ止まり（前回 W11 の残件・partial）** `-1`（GPT -1 / Opus closed → 採用 -1）
  > Reject 後の GET・世代比較・再投影は実装されたが、GET 失敗や世代追い越しで再試行上限に達すると警告ログを出して後続 install 待ちに留まる。打ち切りを観測可能な未収束状態として残し、後続 install と突き合わせる設計が望ましい。
  > 対象ファイル: `client/host-server/src/inventory_despawn.rs:440-481,520-613`, `client/host-server/src/host_loop.rs:1531-1578,2035-2186`

### client/app

- **W5: `system_ui/mod.rs` の分割後も肥大が surface / extract / scene / host `edit.rs` へ移転し、DashState も広い可変境界のまま（前回 W6 を superseded / partial）** `-2`（Opus -2 / GPT -1 → 採用 -2）
  > `system_ui/mod.rs` は 6,645 → 337 行に縮小したが、`surface/desktop/mod.rs`（約 3,595 行）、`surface/xr/core.rs`（全体 4,104 行）、`spatial_lens/extract/mod.rs`（3,374 行）、`scene/mod.rs`（3,067 行）、host `edit.rs`（5,215 行）が肥大し、S27 の解体は名目に近い。`DashState` も資格情報・接続編集・入室状態が同一可変境界に残る。
  > 対象ファイル: `client/app/src/surface/desktop/mod.rs`, `client/app/src/surface/xr/core.rs`, `client/app/src/spatial_lens/extract/mod.rs`, `client/app/src/scene/mod.rs`, `client/app/src/system_ui/dash/state.rs`, `client/host-server/src/edit.rs`

- **W11: S28 の Hierarchy フィルタ／EntityId 採番 API が本番 UI・`CreateNode` 経路に未配線** `-1`（GPT -1 / Opus なし → 採用 -1）
  > Hierarchy フィルタは単体テストのみで検索入力 UI からの設定呼び出しが無い。新しい EntityId 採番関数も本番 `CreateNode` から呼ばれず Desktop の送信値は `new_entity_id: 0` のまま。
  > 対象ファイル: `client/app/src/spatial_lens/extract/mod.rs:397-429`, `client/app/src/surface/desktop/mod.rs:1806-1849`, `client/shared-sim/src/ids.rs:113-134`

## 横断評価層

### テスト戦略

- **W8: `operator_prefs` の epoch テストがプロセス全域の `AtomicU64` を共有し、Windows 全件実行で毎回 6 件失敗** `-1`（Opus -1 / GPT 未実行 → 採用 -1）
  > `REMEMBER_CLEAR_EPOCH` を別経路テストがロック無しで進めるため、`clear_without_remember_me_does_not_bump_epoch` が `left: 2, right: 1` で落ち、`PREFS_ENV_LOCK` の `PoisonError` で後続 5 件が連鎖失敗する（Windows ローカルで 2/2 再現、Ubuntu CI は緑）。epoch の注入化と poison 回避が必要。
  > 対象ファイル: `client/app/src/operator_prefs.rs:38-50,747-755,964,1541-1556`, `client/app/src/surface/desktop/session_flow.rs:416,426`

### 変更容易性・保守性

- **W9: 状態表現の並走 — Sheet → Arena 写しに S26 の SimPatch 経路が加わり二重化、`live_edit.rs` 文書も古い（前回 W7 を open / partial）** `-1`（Opus -1 / GPT -1 → 採用 -1）
  > 毎 tick の `sync_dirty_sheet_to_arena_work` が残ったまま `apply_sim_patches` が追加され、同じ列への書き込み順序・競合時の不変条件が 1 か所に集約されていない。`live_edit.rs` 冒頭文書も「SimPatch は積まない」と古いまま。
  > 対象ファイル: `client/host-server/src/sim/epoch.rs:698-794,1322-1395`, `client/host-server/src/live_edit.rs:34-43,178`

- **W10: `client/` 配下の `allow(dead_code)` が 60 → 120 件に倍増し、過ぎたスライスを指す古い理由とモジュール文書のずれ** `-1`（Opus -1 / GPT なし → 採用 -1）
  > TODO/FIXME が 0 件である一方、`allow(dead_code)` が倍増し「後続スライスで結線」のまま完了済みスライスを指す箇所が多い。`material.rs` / `spatial_lens/mod.rs` / `scene/mod.rs` のモジュール文書も実装済み機能や撤去済み上限が残っている。
  > 対象ファイル: `client/`（`allow(dead_code)` 120 件）, `client/app/src/material.rs`, `client/app/src/spatial_lens/mod.rs`, `client/app/src/scene/mod.rs`

### セキュリティ・配布可能性

- **W6: `auth`/`assets`/`world` の 3 サービスで `decimal 3.2.0` / `hpax 1.1.0` の `mix hex.audit` が失敗し、`main` の World CI も赤** `-1`（GPT -2 / Opus 記録のみ → 採用 -1、人に回す対象）
  > 旧 Ash 勧告は解消したが、新たに `decimal`（1 件）と `hpax`（3 件）の MEDIUM 勧告で 3 サービスとも `hex.audit` が exit 1。`main` の World Server CI も #630 マージ後から赤いままパスフィルタで放置されている。依存更新は guardrails 上「人に回す」対象のため中間点 `-1` とし、到達可能性メモ付きでの更新と日次監査ジョブを推奨する。
  > 対象ファイル: `auth-server/mix.lock`, `assets-server/mix.lock`, `world-server/mix.lock`, `.github/workflows/world-server-ci.yml`

### プロジェクト全体設計

- **W2: S1〜S28 の 40 本超の PR が `architecture/` の保証表・信頼境界表・現行コード地図を 1 行も更新していない** `-3`（Opus -3 / GPT なし → 採用 -3）
  > S1〜S28 で 12 種の編集 op、co-editor RBAC・保護ロック・サブツリー ACL、SceneSnapshot・`op_chain_hash`・`visual_overrides`・PlannedHandoverBundle、Save のコンポーネント全置換・出所検査が入ったにもかかわらず、`.workspace/0_doc/architecture/` の更新は 0 件。`client.md` には撤去済みの「16 スロット上限」や実装済みの「Dual-AST Kernel」が非保証のまま残る。前回 P2-9 で自ら定めた「スライス完了条件に `current/` の更新」を直後に破っている。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md`, `.workspace/0_doc/architecture/client.md`, `.workspace/0_doc/architecture/world-server.md`, `.workspace/0_doc/architecture/protocol.md`, `.workspace/0_doc/architecture/current/`, `.workspace/roadmap/README.md:45`

---

**採用マイナス合計: -20点（13項目）**
