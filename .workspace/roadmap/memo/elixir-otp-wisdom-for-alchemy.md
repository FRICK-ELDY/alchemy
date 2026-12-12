# Alchemy メモ — Elixir / OTP の歴史から取り入れる知恵（巨大な分散 OTP システムとしての Alchemy）

* **種別**: `memo/` アーキテクチャ思想・長期設計指針（正本ではない。実装時は各品質本線・スライスへ落とし込む）
* **日付**: 2026-12-12
* **関連**: [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md)（品質本線正本） · [`elixir-actor-vs-scene-store-sim-arena.md`](elixir-actor-vs-scene-store-sim-arena.md)（アクターモデルとの構造対比） · [`co-creation-platform-consolidation-plan.md`](co-creation-platform-consolidation-plan.md)（S23〜S28 計画）
* **目的**: コントロールプレーン（Elixir / BEAM）とデータプレーン（Pure Rust：`Scene Store × Sim Arena + Host-Sequenced CRDT`）を横断し、**「Alchemy 全体が 1 つの巨大な分散 OTP システム」** として振る舞うために、Erlang/Elixir/OTP の約 40 年の運用史から取り入れるべき知恵と避けるべき罠を整理する。

---

## 1. 目指す姿：「Alchemy 全体が 1 つの巨大な分散 OTP システム」

Alchemy は言語を 2 つに分けているが、設計思想は 1 つに収束している。

- **コントロールプレーン（本家 Elixir / BEAM）**: `world-server`・`auth-server`・`assets-server`
  - 永続台帳（canonical / ManifestSeal）、認証・権限、死活監視、フェイルオーバー（`host_generation` CAS）、プロセス監視（Supervision Tree）を担う。
- **データプレーン（Pure Rust による OTP 的規律の実装）**: `host-server`・`shared-sim`・`client/app`
  - 単一ライター・不変世代（`ArcSwap<SceneStore>` / 3 面 SoA）・メッセージ駆動（`EditProposal` / `EditCommit` / `SimPatch`）を、GC なし・ゼロコピーで 60Hz〜120Hz 実行する。

この 2 層を俯瞰すると、**「Rust で書かれた超高速なデータプレーン・アクター群を、Elixir のコントロールプレーンが Supervise している」** という巨大な分散 OTP システムの構図になる。

```mermaid
flowchart TB
    classDef beam fill:#5c4d7a,stroke:#c4b5fd,stroke-width:2px,color:#fff
    classDef host fill:#005f73,stroke:#94d2bd,stroke-width:2px,color:#fff
    classDef arena fill:#9b2226,stroke:#f4a261,stroke-width:2px,color:#fff
    classDef client fill:#1b4332,stroke:#74c69d,stroke-width:2px,color:#fff

    subgraph ControlPlane["Control Plane — 本家 Elixir / BEAM (Supervisor & 永続台帳)"]
        direction LR
        WorldSup["world-server Supervision Tree<br/>・死活監視 / host_generation CAS<br/>・Save 検疫 / ManifestSeal / canonical 永続"]:::beam
        AuthAssets["auth-server / assets-server<br/>・JWT / Room Token 発行<br/>・軽量ヘッダ検証 / Quarantine Behaviour"]:::beam
    end

    subgraph DataPlaneHost["Data Plane: Host Authority — Pure Rust (被監視ワーカー)"]
        direction TB
        Gate["検疫ゲート & シーケンサ (host-server)<br/>・actor_id 検証 / 値域検証<br/>・(host_epoch, room_seq) 全順序化"]:::host
        Ring1["疎アクター: SceneStore (Ring 1)<br/>・Host-Sequenced CRDT / SparseSet"]:::host
        Ring2["密アクター: SimArena (Ring 2 / 60Hz)<br/>・3面 SoA / Depth Bucket / 段階物理"]:::arena
        Gate --> Ring1
        Ring1 -->|"SimPatch Queue (非同期メッセージ)"| Ring2
    end

    subgraph DataPlaneClient["Data Plane: Client Replicas — Pure Rust (不変スナップショット読取)"]
        direction LR
        Replica["Read-Only Replica<br/>・ArcSwap&lt;SceneStore&gt; + EpochSnapshotPair<br/>・FrameViewPair (1フレーム凍結)"]:::client
        Overlay["Uncommitted Overlay (Published 非汚染)<br/>・Draft / PendingOps<br/>・Reject 時は破棄で1フレーム復帰"]:::client
        Replica --- Overlay
    end

    WorldSup -.->|"Supervise / Handover・CrashPromote 統制"| Gate
    Gate -->|"明示 Save (canonical 反映)"| WorldSup
    Ring1 -->|"確定レーン: …/edit (EditCommit / RoomSnapshot)"| Replica
    Ring2 -->|"揮発レーン: …/scrub & RenderFrame (30Hz latest)"| Replica
    Overlay -->|"EditProposal / 揮発 Scrub"| Gate
```

---

## 2. Elixir / OTP の歴史から取り入れる 7 つの知恵

Erlang/OTP が電話交換機（1986 年〜）と大規模分散インフラで培ってきた「壊れずに走り続けるための知恵」のうち、Alchemy の空間エンジン・共同創作基盤へ直接取り込めるものを 7 つに整理する。

### 知恵 1: Supervision と「障害を前提にした境界」（Let it crash の分散適用）

- **OTP の歴史**: 「バグや障害をゼロにする」のではなく、「壊れたワーカーを素早く隔離し、既知のクリーンな状態から再起動する（Let it crash）」ことで 99.9999999% の可用性を達成した。
- **Alchemy への取り込み**:
  - **Host 障害（`CrashPromote` / `PlannedHandover`）**: `host-server` が突然死しても、`world-server` が `host_generation` を CAS で切り上げ、生き残りレプリカの最新 `SceneStore` + `op_chain_hash` から新ホストを立ち上げる（S24〜S25 路線）。
  - **Client の Published 非汚染**: UI 予測や入力処理で不整合が起きても、確定世代（`Arc<SceneStore>` / `EpochSnapshotPair`）を一切汚さない。Reject や欠落が起きたら複雑な逆算修復をせず、`PendingOps` を捨てる／`RoomSnapshot` で丸ごと差し替えることで 1 フレームでクリーン状態へ戻す。
  - **境界の原則**: 「失敗したら安全側（クリーン状態）へ倒す」のは状態復旧の話であり、認証・署名・`ManifestSeal`・ACL の検証は絶対に fail-open にしない。

### 知恵 2: 決定論リプレイと高い観測性（`:sys` / Tracing の系譜）

- **OTP の歴史**: アクターの状態遷移がメッセージ列で駆動されるため、`:sys.trace` やイベントログによって「何が起きたか」を後から追える観測性が運用を支えてきた。
- **Alchemy への取り込み**:
  - `client/shared-sim` は OS 時計・スレッド・ソケットに依存しない純粋コアである。
  - **「初期 `SceneStore` スナップショット ＋ Host が採番した確定 Op 列 `(host_epoch, room_seq)`」** を記録すれば、共同編集の競合・Undo・ホスト交代・循環移動といった再現困難なバグを **100% 決定論的にリプレイ・回帰テスト化** できる。
  - 本家 BEAM の非同期プロセス間はメッセージ到着順が非決定論になり得るが、`Host-Sequenced` な `shared-sim` は完全決定論にできるため、テストとデバッグの武器として本家以上の強みになる。

### 知恵 3: バックプレッシャー・負荷遮断・最新値優先（Mailbox 溢れ対策 / `GenStage` の系譜）

- **OTP の歴史**: Erlang/Elixir 運用史で最も多い実障害の 1 つが **「無制限 Mailbox による遅延雪崩とメモリ枯渇（遅いコンシューマーにメッセージが無限に積まれる問題）」** である。ここから `GenStage` や明示的デマンド制御・負荷遮断（Load Shedding）が生まれた。
- **Alchemy への取り込み**:
  - **揮発レーン（`…/scrub` / `RenderFrame`）はキューを積まない**: 常に「最新値で上書き（Coalescing / Drop-oldest）」を徹底し、処理が追いつかないときに古い姿勢データを溜め込まない。
  - **確定レーン（`…/edit` / `Patch Queue`）に明示的な上限を設ける**:
    - 1 クライアントあたりの未確定 `EditProposal` 数や 1 Tick あたりの `SimPatch` 処理量に上限を持たせる。
    - 増分キャッチアップ（`op_chain_hash` 差分再送）の遅れがしきい値を超えた遅いクライアントに対しては、延々と過去 Op を流し続けず **即座に `RoomSnapshot` へフォールバック（Snapshot Cut）** して帯域とメモリを守る。
  - **受信者別 `V_ack` を持たない方針**（`scene_store_sim_arena.md` の禁止事項）は、まさにホスト側 Mailbox / 状態爆発を防ぐ OTP 的な負荷遮断と一致している。

### 知恵 4: 無停止スキーマ進化と明示的バージョン契約（OTP `code_change/3` の系譜）

- **OTP の歴史**: 電話交換機や常時稼働サーバではプロセスを止めずに構造体（状態）を更新する必要があり、`code_change(old_vsn, state, extra)` のように「状態スキーマのバージョンを明示して変換する」文化が根付いた。
- **Alchemy への取り込み**:
  - 共同創作された World は長期にわたり保存（canonical / Save）され、クライアントやコンポーネント定義（`ComponentKind` / `FieldSpec` 単一レジストリ）は継続的に進化する。
  - `Save` フォーマット・`RoomSnapshot`・コンポーネント定義に **明示的なスキーマバージョンと未知フィールドの安全な扱い（丸め・無視・変換境界の明文化）** を早い段階で組み込むことで、過去の World 資産を壊さずにエンジンを進化させられる。

### 知恵 5: Reduction / 時間予算による公平性（BEAM スケジューラの思想）

- **OTP の歴史**: BEAM の強みは「1 個の重い処理が CPU を独占して他全員を止めない」公平性にある。各プロセスは Reduction（操作回数予算）を使い切ると強制的に譲る（Preemptive Scheduling）。
- **Alchemy への取り込み**:
  - 60Hz シミュレーション（16.6ms 予算）に BEAM のプリエンプション自体は持ち込めないが、**「1 ユーザー・1 コンテンツに全体のフレーム予算を食わせない」** という公平性の思想は必須になる。
  - 特に将来 **Dual-AST（UGC ロジック / スクリプト実行）** や大量コンポーネント編集が本格化したとき、
    - 1 Op バッチの最大サイズ／最大ノード変更数
    - 1 Tick あたりの Dual-AST 実行ステップ予算（Fuel / Instruction Budget）
    - 1 フレームあたりの GPU パック上限・LOD 縮退
    といった「時間・計算予算の契約」を最初から組み込んでおくことが、荒らしやバグのある UGC からルーム全体を守る防波堤になる。

### 知恵 6: Functional Core, Imperative Shell と `Behaviour` 契約分離

- **OTP の歴史**: 良い Elixir システムは「状態遷移の純粋ロジック」と「プロセス・I/O の殻（`GenServer`）」を分離し、差し替え点は `Behaviour` で契約を固定する。
- **Alchemy への取り込み**:
  - Elixir 側（`Assets.Quarantine.Worker` / `World.Verifier.RippleEngine`）ですでに採っている `Behaviour` 契約分離と完全に同じ流儀を、Rust 側でも徹底する。
  - 純粋コア（`shared-sim` / `alchemy-client-core`）は I/O・時計・スレッド・描画に依存せず、外殻（`host-server` / `client/app`）がトランスポートと OS 境界だけを持つ。
  - 物理（`RigidSolver` 境界）やフィールド定義（`FieldSpec` 単一レジストリ）も、契約と実装を分けることで段階導入と差し替えを壊れにくくする。

### 知恵 7: 粒度の規律 —「なんでも細粒度アクター」にしない

- **OTP の歴史**: Elixir でも「1 データ = 1 プロセス」の乱用（Process Bottleneck / メッセージ過多）はアンチパターンとされ、**プロセスは「コード整理の単位」ではなく「並行性・障害隔離・状態所有の境界」として切る**（Saša Jurić『Elixir in Action』の鉄則）。
- **Alchemy への取り込み**:
  - 3D 空間では「1 Entity = 1 Actor」ではなく **「`SceneStore` 全体（疎）」「`SimArena` 全体（密）」というドメイン境界（Arena-as-Actor）** で切る。
  - 今後機能が増えても、むやみにスレッドや Mutex や独立状態マネージャを増やさず、「この状態の単一ライターは誰か？」「障害隔離の境界はどこか？」を常に問い、時間軸別 SSoT の原則を守る。

---

## 3. 反面教師：BEAM の歴史から「持ち込まない」と決めること

知恵を活かすのと同じくらい、「何が BEAM 固有で、Alchemy のデータプレーンには持ち込んではいけないか」を明確にしておく。

| 持ち込まないもの | 理由（Alchemy での代替） |
| :--- | :--- |
| **密データプレーンへの VM 境界・GC 持ち込み** | 60Hz 連続配列計算・GPU 転送でマーシャリングとコピーが致命傷になる（過去 Elixir `host-server` 断念の教訓）。Pure Rust + 3 面 SoA を維持する |
| **信頼済みクラスタ前提の Distributed Erlang フルメッシュ** | インターネット越しのクライアント／ホストは未信頼（Untrusted Host 前提）。Zenoh + Room 鍵 AEAD + 検疫ゲート + `world-server` 最終検疫を維持する |
| **隠れたグローバル共有可変状態（ETS / `Arc<Mutex<...>>` の乱用）** | 「ちょっと便利だから」と Mutex や別 `HashMap` に状態を逃がすと、Snapshot Isolation と Published 非汚染が一瞬で崩壊する（旧 `extract.rs` / `draw_world` の教訓） |
| **1 エンティティ = 1 独立スレッド／独立状態機械** | キャッシュ局所性と Depth Bucket 一括伝播が崩れる。マクロはアクター境界、ミクロは SoA / DOD を守る |

---

## 4. 今後のロードマップとの接続メモ

| 知恵（OTP の系譜） | Alchemy での具体的な適用先・検討タイミング |
| :--- | :--- |
| **1. Supervision & 障害前提復旧** | S24〜S25（`PlannedHandoverBundle` 結線・`CrashPromote` の `SceneStore` 昇格）、`world-server` の `host_generation` 監視 |
| **2. 決定論リプレイ & 観測性** | `shared-sim::scene_store` の Op ログ記録＋リプレイテストハーネス（共同編集・Undo・Handover の回帰テスト基盤） |
| **3. バックプレッシャー & Snapshot Cut** | `host-server` の `EditProposal` レート制限、`Patch Queue` 上限、`op_chain_hash` 乖離時の `RoomSnapshot` 強制切替基準 |
| **4. 無停止スキーマ進化 (`code_change`)** | `SceneStore` / `Save` / `RoomSnapshot` のバージョンヘッダと `FieldSpec` レジストリ互換ルール |
| **5. Reduction / 計算予算** | S28 以降の汎用 **Dual-AST** 実行ステップ予算（Fuel）、大規模シーン時の描画・パック上限設計 |
| **6. Functional Core / `Behaviour`** | S26（`SceneStore --SimPatch--> SimArena` 一本化）、S27（モノリス解体＋`alchemy-client-core` 移設と `wasm32` 検証） |

---

## 5. まとめ

Elixir / OTP が 40 年かけて証明したのは、**「並行・分散システムを壊さず大きくする鍵は、ロックの巧みさではなく『所有権の単一化・不変世代・メッセージ境界・障害前提の復旧』にある」** という事実である。

Alchemy は、コントロールプレーンに本家 Elixir/BEAM を据え、データプレーンには Rust で同じ規律をゼロコピー再実装したことで、言語の境界を越えて **1 つの巨大な分散 OTP システム** として進化できる土台を手に入れた。今後の機能追加（特に Handover・大規模共同編集・Dual-AST・永続 World 進化）では、本メモの 7 つの知恵を設計レビューのチェックリストとして活用する。
