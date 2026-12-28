# Formula の表現力と共同編集を広げる設計・実施計画 — ProtoFlux 公開コアの分析から

- **策定日**：2026-12-29。対象は [Alchemy `7a82332`](https://github.com/FRICK-ELDY/alchemy/tree/7a8233275b65484d9511c1afd4e42380b35c39e2) と [ProtoFlux `f22a65d`](https://github.com/Yellow-Dog-Man/ProtoFlux/tree/f22a65d57207702bf854e9f8d9d185495e551352)。
- **位置づけ**：[Dual-AST Kernel](dual-ast-kernel-plan.md)・[共通ノードツールとテキスト編集](protoflux-node-and-text-plan.md) の後続。既存の Formula に限定し、Shader の言語仕様は変更しない。
- **正本**：[ロードマップ管理ルール](../README.md) に従い、優先度・担当は各 Issue、仕様・完了条件・進捗は各スライス。以下は設計判断と推奨着手順であり、現行の保証や出荷済み機能の一覧ではない。

## 1. 目標と最初に通す体験

作者が 3D でつないだ回路をテキストで直し、再び空間に戻っても、入力、発火順、状態の意味が変わらないようにする。**ProtoFlux からは接続支援・実行の観察・状態管理の考え方を取り入れ、実行は既存の Rust Dual-AST Kernel に一本化する。**

最初の題材は「スライダーで点滅周期を変える照明」。作者が `F32` の周期を `OnTimer` につなぎ、テキストで周期の下限を調整して 3D に戻る。別の作者が配線を整理しても周期は飛ばず、監視先を交換しただけでは発火しない。表示値がプレビューか、ホストのどの tick の値かを区別できる。途中でホストが交代しても、互換な予約だけが引き継がれる。

最初の出荷単位は周期の往復だけとする。実測値配信や言語拡張を待たせない。最後に同じシーンを Desktop・XR の双方で編集し、他者の変更、Undo、ホスト交代を含む操作記録を残す。

## 2. 公開コードを読んで決めたこと

[公開範囲](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/README.md#L1-L23) は主に実行コア。Resonite の大半のノード、`FrooxEngineExecutionRuntime`、バインディング生成器は含まれない。製品の UI、権限、通信や実機速度はこの資料から推定しない。

### 採用する設計

- **ポートを宣言し、利用側の解釈を揃える。** [メタデータ](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Node%20Management/Metadata/NodeMetadataHelper.cs#L13-L77) と [型変更の連鎖テスト](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core.Tests/OverloadTests.cs#L619-L674) を参考にする。Alchemy は静的な型規則から直結、明示変換、拒否理由を返す。他者の配線を推論だけで書き換えない。
- **観測と変更を分ける。** [値と発火の通知](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Core%20Nodes/ExternalDisplay.cs#L8-L60) と [書き込みの成否](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Core%20Nodes/Write.cs#L10-L27) を別に表す。Alchemy はさらに効果の発行とホスト台帳への適用を区別する。診断を新たな書き込み経路にしない。
- **編集 ID と状態の寿命を分ける。** [Store の並べ替えテスト](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core.Tests/StoreTests.cs#L59-L114) は Local が毎回 1、Store は 1 → 2 → 3、再配置・復元後は 4 になる例。同じノードを並べ替える保証を、異種ノードへの置換やプロセスをまたぐ復元まで拡大解釈しない。
- **予約時と満了時の値を区別する。** [値付き遅延](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Core%20Nodes/Async/Delay.cs#L63-L74) の発想を採る。[コンテキスト捕捉の例](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core.Tests/ExecutionContextTests.cs#L310-L347) のような過去のローカルと現在の共有状態の混在は、値の取得時点を明示して扱う。

### 検証してから決める設計

- [条件入力](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Core%20Nodes/Operators/Conditional.cs#L8-L22) は選んだ側を読む。現在の `Select` は両枝の値が必要。未選択側の計算失敗を無視する仕様と、不要な命令を実際に省く最適化は別々に検証する。
- [変更追跡](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core.Tests/ChangeTracking.cs#L14-L81) は連続入力と通知先を分ける。一方 [Rebuild](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Runtime/ExecutionRuntime.cs#L203-L226) は実行列を消して組み直す。変更通知、値の再計算、構造の再コンパイルを混同しない。
- [入れ子の実行](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Special%20Nodes/NestedNode.cs#L314-L351) は、まず同一 Root 内の純粋式の再利用に限定する。[中継 1 万個の試験](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core.Tests/OptimizationTests.cs#L16-L53) は特定の継続列が 1 ステップになる検査であり、速度倍率ではない。配線整理は表示側で試す。

### 移植しない設計

- [IL の書き換え](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/Weavers/NodeWeaver.cs#L66-L157)、実行時の型登録、CLR 同梱、任意コードの読み込み。既存の閉じた `FormulaOp` と型付き値を用いる。
- [Call を伴う循環](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core.Tests/ValidationTests.cs#L35-L89)、無制限の反復、実時間 `Task.Delay`。深度制限は仕事量の上限ではない。[配送開始時に件数を固定する考え方](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/Execution%20Runtime/Events/ExecutionEventDispatcher.cs#L56-L102) は既存の Delay 二段処理で維持する。
- [DSP の並列実行](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/ProtoFlux.Core/DSP%20Runtime/DSP_Runtime.cs#L35-L79) を共有状態の更新に流用しない。将来並列化する場合も純粋な入力を先に確定し、処理の完了順で効果の順序を決めない。

## 3. Alchemy の現状と変更の境界

1. **入力規則**：[DSL](../../../client/shared-sim/src/dual_ast/ast/formula_dsl/typecheck/impulse.rs) と [実行器](../../../client/shared-sim/src/dual_ast/kernel/formula_impulse.rs) は `OnTimer.in_a` を読めるが、[カタログ](../../../client/shared-sim/src/node_catalog/formula_core.rs) と [結線判定](../../../client/shared-sim/src/dual_ast/ast/formula_connect/port.rs) は入力 0。両者の一致テストに加え、DSL が生成した辺を 3D で再作成できるか検査する。外部参照・フィードバックは通常の値入力とは別に扱う。
2. **観測の出所**：[3D 表示](../../../client/app/src/dual_editor/extract/formula.rs) は `now_sec=0, dt=0`、[表示用評価](../../../client/shared-sim/src/dual_ast/kernel/formula_eval.rs) は空の事前状態を使う。これはプレビュー。実測はホストが既に計算した値を読む。`Display` の Dataflow 時点と、Impulse 終了後の変数値を混ぜない。
3. **読み取り時点**：Dataflow の後に Impulse を処理し、`SetVar` は変数のスロットを更新する。開始時 `x=0, y=x+1` なら `x=10` 直後の直読みは 10、計算済みの `y` は 1 と読める。これは静的な見立てなので、実行試験で確定してから変更の要否を決める。
4. **状態の互換性**：[編集差分](../../../client/shared-sim/src/dual_ast/diff/matcher.rs) は名前を優先し、[IR](../../../client/shared-sim/src/dual_ast/kernel/formula_ir.rs) は `ComponentId` から以前の状態を引く。値の型・有限性だけでは監視先や待機の継続先の変更は分からない。再編集と [ホスト交代](../../../client/host-server/src/sim_state/handover.rs) で同じ互換判定を使う。

### 全スライスで守る条件

- **同じ入力で同じ順序**：同じグラフ・初期状態・入力列・`dt` 列で比較する。Kahn 順と ID による同順位の解決、CSR と深さ優先の Impulse、`Sequence` の 0 側優先、既存予約だけを進めてから満了を配送する順序を維持する。異機種の浮動小数点のビット一致を新たに保証しない。
- **上限を迂回しない**：[ノード上限](../../../client/shared-sim/src/dual_ast/ast/nodes.rs) 1,024、[予算](../../../client/shared-sim/src/dual_ast/kernel/effects.rs) は旧 Logic と共有する評価枠 4,096、Impulse 256 ステップ、効果 256 件。Delay は 1 ノード [8 件](../../../protocol/src/decode_limits/ceilings.rs)、全体 256 件、最長 3,600 秒。展開・再評価にも課金する。SoA と事前確保済みの作業領域を維持する。
- **編集と実行の権限**：編集は既存の署名付き提案・検証・確定を通す。別 Root 接続と保護対象への書き込みを許さない。[ホストによる Ring 1 適用](../../../client/host-server/src/host_loop/tick/dual_ast.rs) と Ring 2 の一時出力を分離する。観測権限を編集権限や同室であることから自動的に導かない。
- **旧ワールドを維持**：演算番号や既存 `Delay` / `Select` の意味を上書きしない。新しい形式は旧版・未知版・不正値・上限の扱いを事前に決める。破壊的なワイヤ変更は `PROTOCOL_PIN` の更新を含める。新規依存は人の事前承認が必要。

## 4. 実施順

優先度は本計画内の区分。各リンク先の `depends_on` は実装上の前提で、一覧の上下関係すべてを待つ必要はない。

### P1 — 作った回路を正しく編集・説明できるようにする

1. [s-1250 周期の 3D・DSL 往復](../slices/world-editing/s-1250-formula-timer-port-parity.md) — 最初の変更。既存表現で完結させる。
2. [s-1251 Display の出所表示](../slices/world-editing/s-1251-formula-display-preview.md) — 遠隔配信に先立って誤認をなくす。
3. [s-1252 読み取り時点の回帰試験](../slices/world-editing/s-1252-formula-tick-semantics.md) — 後続の言語変更と最適化の比較基準。
4. [s-1253 再編集時の状態互換性](../slices/world-editing/s-1253-formula-state-compatibility.md) → [s-1254 ホスト交代への適用](../slices/world-editing/s-1254-formula-handover-compatibility.md)。

### P2 — 創作中に試し、確かめられる範囲を広げる

- [s-1255 型に合う接続候補](../slices/world-editing/s-1255-formula-connection-preview.md) — 変更範囲と拒否理由を確定前に示す。
- [s-1256 ホスト内の観測](../slices/world-editing/s-1256-formula-host-observation.md) → [s-1257 許可された実測表示](../slices/world-editing/s-1257-formula-live-display.md)。後者は権限・失効・帯域の合意が必要。
- [s-1258 発火時の値を保持する遅延](../slices/world-editing/s-1258-formula-captured-delay.md) — 予約単位の値と保存表現を合意してから導入する。

### P3 — 試作と比較で採否を決める

- [s-1259 選択枝だけを読む条件式](../slices/world-editing/s-1259-formula-conditional-evaluation.md) と [s-1260 変更通知・差分評価](../slices/world-editing/s-1260-formula-incremental-evaluation.md) は言語仕様と性能を分けて判定する。
- [s-1261 純粋式テンプレート](../slices/world-editing/s-1261-formula-pure-templates.md) と [s-1262 配線整理](../slices/world-editing/s-1262-formula-wire-routing.md) は、実行機構を増やさず編集体験を改善できるか確かめる。

P3 は根拠を伴う採用・見送りの決定までが成果。検証未実施や単なる延期を「見送りの検証完了」にしない。採用後の本番変更は別途スライス化する。

## 5. 検証と公開条件

調査時に `client/` で実行した基準は次の 72 件。新しい反例、実機操作、ホスト間通信の合格を示すものではない。

```powershell
cargo test --frozen -p alchemy-shared-sim --test 'formula_*'  # 49 件
cargo test --frozen -p alchemy-shared-sim --lib dual_ast      # 17 件
cargo test --frozen -p alchemy-shared-sim --lib node_catalog  # Shader を含む 6 件
```

- [定常時の確保試験](../../../client/shared-sim/tests/formula_kernel_alloc.rs) は暖機後 120 tick、Ring 1 が空、Ring 2 が 1 件の構成。再構築、表示、初回書き込みまで無確保とは言わない。変更対象ごとに試験を拡張する。
- 同じ入力列で値、発火順、保留、打切り位置、Ring 1 の発行元・効果列、Ring 2 出力を比較する。性能は [実測計画](performance-measurement-plan.md) の記録票に従い、定常・編集・初回の費用を分ける。
- 変更した保証・接続は実装と同じ PR で [現行コード地図](../../0_doc/architecture/current/README.md) と [保証表](../../0_doc/architecture/client.md) に反映する。ワイヤ・権限・永続化に触れる場合は [信頼境界](../../0_doc/architecture/trust-boundary.md) も確認する。

ProtoFlux 側は `.NET 11` SDK 未導入のため静的調査のみ。テストの期待値と実行結果を区別し、両実行器の速度の優劣は主張しない。[MIT ライセンス](https://github.com/Yellow-Dog-Man/ProtoFlux/blob/f22a65d57207702bf854e9f8d9d185495e551352/LICENSE)（Copyright (c) 2026 Yellow Dog Man Studios）。本計画は設計・試験観点の参照で、ソースの取り込みは含まない。将来コピーや相当部分を使う場合は出典・版と著作権・許諾表示を保持し、[Alchemy のライセンス境界](../code_artifact.md) を維持する。
