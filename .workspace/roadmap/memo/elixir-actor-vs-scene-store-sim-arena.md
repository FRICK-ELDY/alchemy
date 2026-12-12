# Alchemy メモ — Elixir アクターモデル vs Scene Store × Sim Arena + Host-Sequenced CRDT

* **種別**: `memo/` アーキテクチャ対比・設計背景（正本ではない）
* **日付**: 2026-12-12
* **関連**: [`../scene_store_sim_arena.md`](../scene_store_sim_arena.md)（品質本線正本） · [`inspector-scene-store-sim-arena.md`](inspector-scene-store-sim-arena.md)（クライアント Mirror・Published 非汚染） · [`elixir-otp-wisdom-for-alchemy.md`](elixir-otp-wisdom-for-alchemy.md)（OTP の歴史から取り入れる知恵）
* **目的**: Alchemy の空間コア土台（**Lock-free COW Scene Store × SoA Sim Arena + Host-Sequenced CRDT**）と **Elixir（BEAM）のアクターモデル** の構造的な同型性および決定的な差異を明文化し、設計意図と二言語構成の統一メンタルモデルを残す。

---

## 1. 背景：なぜこの 2 つが似ているのか

Alchemy の初期検討では、`host-server` 自体を Elixir で実装することも試みられた。しかし、60Hz のリアルタイム空間計算や描画・ネットワーク境界において **Erlang VM（BEAM）の外へデータを受け渡すコスト（NIF / Port 境界のマーシャリング・コピー・スケジューラ切替）** がボトルネックとなり、データプレーンは Pure Rust へ舵を切った。

一方、もともと Elixir を選びたかった本質的な理由は **「アクターモデルの規律（可変状態を共有せず、単一ライターとメッセージと不変データで並行性を制御する設計）」** にあった。

その結果、Rust 上でリアルタイム 3D 共同編集の要件を第一原理から突き詰めて設計した **`Lock-free COW Scene Store × SoA Sim Arena + Host-Sequenced CRDT`** は、意図せずとも必然的に **「Rust とデータ指向設計（DOD）の制約下で、BEAM アクターモデルの魂を再構築したアーキテクチャ」** へと収束した。

### 歴史的同型性：電話交換機とリアルタイム 3D 共同編集空間

Erlang（1986 年・Ericsson）が電話交換機 AXD301 のために解いていた問題と、Alchemy が解いている問題は構造的に同じである。

- 多数の参加者が同時に接続し、リアルタイムに状態を書き換える
- ネットワークは遅延・欠落・切断するし、ノード（ホストや端末）は突然落ちる
- それでもシステム全体をグローバルロックで止めることは許されない
- 1 箇所の異常や不正入力が、正常な確定状態を汚染してはならない

この条件を素朴な OOP ＋ `Arc<Mutex<World>>` で解くとロック競合・部分更新・デッドロックに陥るため、突き詰めると **「単一ライター＋不変スナップショット＋メッセージパッシング」** という同じ公理へ辿り着く。

---

## 2. 構造対比の全体像

```mermaid
flowchart LR
    classDef beam fill:#5c4d7a,stroke:#c4b5fd,stroke-width:2px,color:#fff
    classDef store fill:#005f73,stroke:#94d2bd,stroke-width:2px,color:#fff
    classDef arena fill:#9b2226,stroke:#f4a261,stroke-width:2px,color:#fff

    subgraph BEAM["Elixir / BEAM アクターモデル"]
        direction TB
        B1["Mailbox (FIFO 直列化)"]:::beam
        B2["GenServer (Single-Writer)"]:::beam
        B3["Immutable Data (構造共有)"]:::beam
        B4["Message Passing (プロセス間コピー)"]:::beam
        B5["Let it crash + Supervisor"]:::beam
        B1 --> B2 --> B3 --> B4 --> B5
    end

    subgraph Alchemy["Alchemy (Scene Store × Sim Arena + Host-Sequenced CRDT)"]
        direction TB
        A1["2系統レーン (確定 …/edit vs 揮発 …/scrub)<br/>+ Host 連番 (host_epoch, room_seq)"]:::store
        A2["2つの時間軸アクター<br/>疎: SceneStore (Ring 1) / 密: SimArena (Ring 2)"]:::store
        A3["Lock-free COW (ArcSwap&lt;SceneStore&gt;)<br/>+ 3面 SoA (Prev / Published / Work)"]:::arena
        A4["ゼロコピー読取 (FrameViewPair)<br/>+ Patch Queue (SimPatch 一括 Drain)"]:::arena
        A5["Published 非汚染 (Draft/Pending 破棄)<br/>+ Elixir world-server による Supervision"]:::store
        A1 --> A2 --> A3 --> A4 --> A5
    end

    B1 -. "全順序化 + レーン分離へ進化" .-> A1
    B2 -. "Arena-as-Actor へ粒度再設計" .-> A2
    B3 -. "GC なし・ゼロコピー世代出版へ" .-> A3
    B4 -. "境界外はメッセージ・内は連続 SoA" .-> A4
    B5 -. "クライアント復帰 + 分散フェイルオーバー" .-> A5
```

---

## 3. 本質的に同じ点（アクターモデルの継承）

| 設計軸 | Elixir / BEAM アクターモデル | Alchemy（Scene Store × Sim Arena + Host-Sequenced CRDT） |
| :--- | :--- | :--- |
| **単一ライター（Single-Writer）** | 状態を変更できるのはその `GenServer` プロセスのみ | 疎状態は `SceneStore`（Host 検疫ゲート経由）、密状態は 60Hz `SimArena` の単一ライターのみが更新する |
| **入口の直列化（Serialization）** | 外部からの更新要求は Mailbox に並び、1 つずつ順番に処理される | 外部からの `EditProposal` は Host 検疫ゲートで `(host_epoch, room_seq)`（現行 `host_generation` + `scene_rev`）に全順序化される |
| **不変スナップショット（Immutability）** | データは不変。更新時は新バージョンを生成し、旧版を参照する処理と競合しない | `ArcSwap<SceneStore>` と `EpochSnapshotPair` により、読み手はフレーム先頭で 1 回凍結（`FrameViewPair`）すればロック待ちゼロで一貫した世代を読める |
| **共有可変状態の排除（Share Nothing）** | プロセス間で可変メモリを直接共有せず、値（メッセージ）で通信する | 層間は `EditProposal` / `EditCommit` / `SimPatch` で繋ぎ、疎アクター（Ring 1）→ 密アクター（Ring 2）間すら `Patch Queue` 越しの一括 Drain で疎結合を保つ |
| **純粋コアと副作用の殻** | 純粋関数モジュール（ロジック）と `GenServer`（I/O・状態保持）を分離する | `shared-sim` は描画・時計・スレッド・ソケット非依存の純粋コア。`host-server`（`LiveEditLedger` facade）が検疫・採番・Zenoh・Save I/O の薄い殻を担う |
| **障害時の非汚染** | 不正やクラッシュが他プロセスの状態を壊さない（Let it crash） | 確定面（Published）は UI から絶対に書き換えない。操作中の値は `Draft` / `PendingOps` に隔離し、Reject 時は破棄するだけで 1 フレームで確定状態へ自動復帰する |

---

## 4. 決定的に違う点（Rust / 空間エンジンならではの進化）

似ているからこそ、**「なぜ BEAM そのままではなく Rust のこの構造でなければならなかったのか」** という差分が明確になる。

### ① 粒度の再発明：「1 Entity = 1 Actor」ではなく「Arena-as-Actor」

- **Elixir**: 軽量プロセスを数十万〜数百万単位で立てられるのが強みだが、3D 空間で「1 Entity = 1 GenServer」にすると、毎フレーム 60Hz の座標更新・Depth Bucket による親子ワールド行列伝播・空間クエリでメッセージ爆発と CPU キャッシュミスが起きる。
- **Alchemy**: アクターの境界を Entity 単位にせず、**「`SceneStore` 全体（疎）」「`SimArena` 全体（密）」というマクロな領域単位でアクター境界を切った（Arena-as-Actor）**。
  - 境界の外はアクターモデル（メッセージと不変スナップショット）で安全性を保ち、
  - 境界の中は `SparseSet` と連続 SoA 配列でキャッシュ効率・SIMD 適性を最大化する。
  - **「マクロはアクターモデル × ミクロはデータ指向設計（DOD）」** のハイブリッド構造である。

### ② 外は完全不変・中だけ破壊的一括更新（3 面 SoA ＋ COW 出版）

- **Elixir**: プロセス間メッセージは原則ヒープコピー（巨大バイナリを除く）が走り、別プロセスから毎秒 60 回シーン全体を読み出す用途ではコピーコストや ETS アクセスが重荷になる。
- **Alchemy**:
  - 疎データ（`SceneStore`）は **Lock-free COW（`ArcSwap<SceneStore>`）** で読取コピーゼロ・ロック待ちゼロ。
  - 密データ（`SimArena`）は **`Prev`（Epoch N-1 / Read-Only）・`Published`（Epoch N / Read-Only）・`Work`（Epoch N+1 / Single-Writer）の 3 面ローテーション**（＋ 2-Frame Dirty Carry-Over）。
  - 外の読み手（GPU 描画・30Hz 配信）から見れば **完全に Immutable な世代スナップショット** である一方、Tick 実行中の `Work` 面だけは **Single-Writer として連続メモリをインプレース高速更新** できる。

### ③ Mailbox の 2 系統分離（確定レーン vs 揮発レーン）

- **Elixir**: 標準の Mailbox は単一の FIFO キューであり、高頻度の揮発データと欠落不可の確定コマンドをそのまま同じキューへ流すと、揮発データが確定処理を詰まらせる（あるいは古い値が溜まる）。
- **Alchemy**:
  - **確定レーン（`…/edit`）**: 生成・削除・親子変更・確定プロパティ編集。Host-Sequenced CRDT で全順序・欠落不可（欠落時は `RoomSnapshot`）。
  - **揮発レーン（`…/scrub` & `RenderFrame` 30Hz）**: ドラッグ中の姿勢プレビューや毎ティック座標。CRDT を通さず最新値優先で上書きし、履歴を積まない。
  - リアルタイム 3D 共同編集に最適化した「2 クラス Mailbox」への拡張になっている。

### ④ 公平性優先の GC VM vs 決定論的リアルタイム予算（GC ゼロ・アロケーションゼロ）

- **Elixir / BEAM**: 1 つの処理が他を飢餓させない「ソフトリアルタイムな公平性（Reduction プリエンプション＋プロセス単位 GC）」に特化しているため、60Hz（16.6ms 予算）や 90〜120Hz VR 描画で求められるハードリアルタイム寄りの連続数値計算・ゼロアロケーションとは最適化目標が異なる。
- **Alchemy**: Rust の所有権と事前確保 SoA バッファにより、**GC 停止ゼロ・ホットパスでの毎フレーム文字列／ヒープ確保ゼロ** でアクターモデルの安全性だけを取り出している。

### ⑤ 信頼済みクラスタ前提 vs 未信頼インターネット空間（Host-Sequenced CRDT）

- **Elixir**: Distributed Erlang はデータセンター内の信頼されたノード同士を繋ぐ前提であり、悪意ある入力や改ざんされうるクライアント端末が直接参加する空間にはそのまま適用できない。
- **Alchemy**:
  - 入口の検疫ゲートで `Room Token sub` による `actor_id` 強制上書き・値域検証・`SoftLease` / ACL 検証を実施。
  - データモデルは **CRDT**（Kleppmann 循環防止＋Property-level LWW）、確定順序は **Host 連番 `(host_epoch, room_seq)`** とすることで、純粋 P2P CRDT の無限ログ・過去巻き戻しコストを避けつつ、ホスト交代（`host_generation` 切上げ）や Late Join 収束に耐える分散合意を実現している。

### ⑥ 非決定的なメッセージ到着 vs 完全決定論コア

- **Elixir**: 複数プロセス間のメッセージ到着順はスケジューリングに依存するため、本質的に非決定論になりやすい。
- **Alchemy**: `shared-sim` を OS 時計・スレッド・ソケットから完全に切り離し、Host 採番済みの確定 Op 列と固定 60Hz Tick で駆動するため、同じ入力列を与えればホストでもクライアントでもテストハーネスでも **完全に決定論的な状態遷移** が再現できる。

---

## 5. 一覧比較サマリ

| 観点 | Elixir / BEAM アクターモデル | Alchemy（Scene Store × Sim Arena + Host-Sequenced CRDT） |
| :--- | :--- | :--- |
| **主戦場** | コントロールプレーン（接続管理・監視・永続台帳・耐障害） | データプレーン（60Hz 空間実行・90〜120Hz 描画・リアルタイム共同編集） |
| **アクター粒度** | 細粒度（数万〜数百万プロセス） | 領域粒度（**Arena-as-Actor**：疎 `SceneStore` × 密 `SimArena`） |
| **メモリモデル** | プロセス独立ヒープ + プロセス単位 GC | 3 面 SoA 連続配列 + Lock-free COW (`ArcSwap`) + GC なし |
| **読取コスト** | メッセージコピー / ETS 参照 | ゼロコピー・ロックフリー（1 フレーム 1 回 `FrameViewPair` 凍結） |
| **メッセージ分類** | 基本は単一 FIFO Mailbox | 2 系統分離（確定 `…/edit` vs 揮発 `…/scrub` & `RenderFrame`） |
| **分散前提** | 信頼済みクラスタ（Distributed Erlang） | 未信頼クライアント・Untrusted Host 前提（検疫ゲート＋Host-Sequenced CRDT） |
| **決定論性** | プロセス間順序は非決定論になり得る | `shared-sim` 純粋コア＋Host 連番により完全決定論 |

---

## 6. まとめ：二言語構成でもメンタルモデルが断絶しない強み

Alchemy は、コントロールプレーンに **Elixir**、データプレーンに **Rust** を採用する二言語アーキテクチャである。通常、二言語構成では「サーバ側とエンジン側で設計思想・並行モデルが別物になり、開発者の思考が分断される」というコストが生じやすい。

しかし Alchemy では、Rust 側の土台が `Lock-free COW Scene Store × SoA Sim Arena + Host-Sequenced CRDT` に収束したことで、

- **コントロールプレーン（Elixir）**: 本家 OTP による単一ライター・不変データ・メッセージ駆動・Supervision
- **データプレーン（Rust）**: DOD / SoA 上で再実装した単一ライター・不変世代・メッセージ駆動・Published 非汚染

というように、**言語をまたいでもメンタルモデルが完全に一貫している**。Elixir で `host-server` を組もうとした当初の直感（アクターモデルへの指向）は捨てられたのではなく、適材適所の役割分担を経て、Alchemy 全体の根幹思想として結実したと言える。
