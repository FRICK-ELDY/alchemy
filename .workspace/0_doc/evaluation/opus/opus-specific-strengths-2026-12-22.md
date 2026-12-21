# Alchemy — プラス点詳細（第1評価者 Claude Opus 5.5 / 2026-12-22）

> 評価対象コミット: `main` `5054ae31`。前回（自系統）`460f83b` から 367 コミット（#635〜#937）。
> 「継続」は前回値の据え置き、「新規」は今回の追加。前回のマイナスを直しただけの変更（P0〜P2 の大半）は、ルールどおりプラスに数えていない（weaknesses の再判定節で closed として扱う）。500 行の二層分割は W5 の解消を超えてリポジトリ全体と CI ゲートに広げた部分だけを新規で数えた。
> 第2評価者（`gpt/`）の文書は参照していない。

## 採点基準

| 点数 | 基準 |
|:---:|:---|
| +1 | 正しく実装されている。問題はないが特筆するほどではない |
| +2 | 業界の一般的なベストプラクティスに沿った、良い設計判断 |
| +3 | 同規模・同種プロジェクトの平均を明確に上回る実装 |
| +4 | プロダクションレベルのゲームエンジン・OSSと比較しても遜色ない実装 |
| +5 | このクラスの個人プロジェクトでは見たことがないレベルの卓越した実装 |

| ブロック | 観点 | 小計 | 前回 | 増分 |
|:---|:---|---:|---:|---:|
| 運営側コア | auth-server | +33 | +33 | 0 |
| 運営側コア | assets-server | +45 | +45 | 0 |
| 運営側コア | world-server | +93 | +90 | +3 |
| 共通契約 | protocol/ | +64 | +58 | +6 |
| 共通契約 | client/shared-sim・client-core | +38 | +29 | +9 |
| ホスト端末 | client/host-server | +78 | +75 | +3 |
| ホスト端末 | client/app（web-guest・音声クレート・HostSupervisor 含む） | +116 | +104 | +12 |
| 転送・エッジ | relay-server / edge / relay-agent / wt-gateway | +33 | +27 | +6 |
| 横断 | テスト戦略 | +54 | +49 | +5 |
| 横断 | 可観測性 | +13 | +13 | 0 |
| 横断 | エラーハンドリング | +9 | +9 | 0 |
| 横断 | 変更容易性・保守性 | +17 | +14 | +3 |
| 横断 | 開発者体験（DX） | +13 | +10 | +3 |
| 横断 | セキュリティ・配布可能性 | +20 | +18 | +2 |
| 横断 | プロジェクト全体設計 | +31 | +27 | +4 |
| | **合計** | **+657** | **+601** | **+56** |

---

## 技術評価層 — 運営側コア

### auth-server（アイデンティティ SSoT）

- **Refresh Token のファミリー回転・再利用検知、RS256 + `kid` + 鍵ローテ、多軸 RL、S2S 内部トークンの prod fail-closed、durable relation outbox、ToS 版ゲート、`age_tier` 導出（継続）** `+33`
  > 前回値を据え置き。期間中の変更は依存のパッチ更新と Web Guest 向け CORS（x0167）程度。当日ローカル CI（Docker・`hex.audit` / format / compile `--warnings-as-errors` / credo `--strict` / test）で auth 205 tests, 0 failures。
  > 対象ファイル: `auth-server/lib/auth/`, `auth-server/lib/auth_web/`

**小計: +33 / -0 = +33点**

### assets-server（CAS・Quota・門番）

- **CAS の access 剥離と GET 門番、Quota 予約 → put → 確定、検疫 Behaviour、BLAKE3 Port プール、Origin Cert v2、Spatial VCS push、SpawnTicket、Prefab v2 ほか（継続）** `+45`
  > 前回の +43 / +2 を据え置き。当日ローカル CI（Docker・`hex.audit` を含む全工程）で assets 261 tests, 0 failures。
  > 対象ファイル: `assets-server/lib/assets/`, `assets-server/lib/assets_web/`

**小計: +45 / -0 = +45点**

### world-server（案内所・門番・監査）

- **ManifestSeal・短命 mTLS・HostAttestation・PoP・Room 鍵 epoch・revision CAS・HostDelegation・handover 二段 CAS・音声通報 API・Save のコンポーネント検証と duplicate 出所検証 ほか（継続）** `+90`
  > 前回値を据え置き。当日ローカル CI で world 485 tests（前回 450）。うち 3 件の失敗はローカル Docker の構成起因で、weaknesses に計上した。
  > 対象ファイル: `world-server/lib/world/`, `world-server/lib/world_web/`

- **Web Guest 向けの WT ticket 発行、Gateway への revoke 通知、Phoenix 上の公開エッジを、Room Token と同じ鍵・同じ claim 検証ベクタで組んだ（新規・x0155 / x015c / x0167）** `+2`
  > `World.WtTicket`（`wt_ticket.ex` L1-40）は Room Token と同じ RS256 / JWKS で、`aud` を設定された Gateway URI に限り（固定文字列 `alchemy-wt-gateway` は明示的に禁止）、`role=guest`・`renewable_until > exp`・`session_pub` の SHA-256 束縛（`spk_hash`）を必須にする。claim の形は `protocol/testdata/wt_ticket/` の共有ベクタで Rust（`alchemy_protocol::wt_ticket`）と突き合わせ、relay-agent も Gateway も同じ検証関数を使う。kick / 退出は `World.GatewayNotify`（`gateway_notify.ex`）で Gateway に届け、静的配信は CSP を `_headers` と一致させるテストで固定する（`plugs/web_guest_static.ex`）。発行・検証・配布の 3 者で claim の解釈が割れない作りは、OAuth の JWT を各サービスが独自に解釈して事故る典型を避けている。
  > 対象ファイル: `world-server/lib/world/wt_ticket.ex`, `world-server/lib/world/gateway_notify.ex`, `world-server/lib/world_web/plugs/web_guest_static.ex`, `protocol/testdata/wt_ticket/`

- **連合アセット URI（`alch://`）を world と protocol の共有ベクタで検証し、StaticMesh の BLAKE3 を Save の出所検疫と `PlaceHashes` に流す（新規・s-814）** `+1`
  > `World.AssetUri`（`asset_uri.ex` L1-25）は `alch:///blob/<64-hex>` と公開 DNS 名つきの形だけを受け、ポート・IP リテラル・単一ラベル・予約 TLD・`%` / `?` / `#` / `@` を拒否する（SSRF と表記ゆれ経由の洗浄を入口で塞ぐ）。正規形は `protocol/testdata/asset_uri_vectors.json` で Rust 側と一致させる。DNS 解決や越境取得は非保証と明記。
  > 対象ファイル: `world-server/lib/world/asset_uri.ex`, `protocol/src/asset_uri.rs`, `protocol/testdata/asset_uri_vectors.json`

**小計: +93 / -0 = +93点**

## 技術評価層 — 共通契約層

### protocol/（ワイヤ契約 SSoT）

- **PROTOCOL_PIN・Manifest / Frame / Input / Presence の責務分離・f64 空間量・キー式ヘルパ・decode 上限・音声ワイヤ（継続）** `+58`
  > 前回値を据え置き。当日 `cargo test`（protocol）約 252 passed / 1 ignored（前回 188）。
  > 対象ファイル: `protocol/src/`, `protocol/proto/`

- **60Hz の FrameDelta を FlatBuffers にし、外側 64 バイトの Ed25519 `verify_strict` → ドメインタグ → `file_identifier` → 深さ・表数・見かけサイズの上限つき Verifier の順で、未検証のバイトを一切読まずに捨てる（新規・s-897〜s-899）** `+4`
  > `frame_delta/decode.rs` L20-58 と `envelope.rs` L11-39 は、署名を先に検証し（弱い鍵は拒否）、8 バイトのドメインタグ `ALCHFD01` で他メッセージとの署名流用を防ぎ、`VerifierOptions { max_depth: 16, max_tables: 64, max_apparent_size: MAX_FRAME_BYTES }` で FlatBuffers の増幅を抑えてから、ゼロコピーのビューで読む。`EntityPose = 104` / `VisualOverride = 24` / ヘッダ 72 バイトをコンパイル時 assert で固定し、`fbs-verify` ジョブ（`protocol-ci.yml`）が flatc v26.12.11 を SHA256 つきで入れて生成コードの差分をゲートする。fuzz ターゲット `decode_frame_delta` とベンチ（`tests/frame_delta_bench.rs`）もある。Bevy や Godot のネットワーク層が「信頼できるピア」を前提にデコードするのに対し、Untrusted Host のフレームを「署名 → 形 → 中身」の順に門番する構成は、プロダクションのリアルタイム基盤と比べても遜色ない。依存（`flatbuffers`）は人の承認を `Cargo.toml` に記録している。
  > 対象ファイル: `protocol/src/frame_delta/decode.rs`, `protocol/src/frame_delta/envelope.rs`, `protocol/fbs/`, `protocol/fb/`, `.github/workflows/protocol-ci.yml`, `protocol/fuzz/`

- **WebTransport 経路の ticket・制御ストリーム・allocate の契約を protocol に置き、world / relay-agent / wt-gateway / web-guest の 4 者が同じ検証関数とベクタを使う（新規・x0155〜x0159）** `+2`
  > `alchemy_protocol::wt_ticket::validate_claims` と `space_transport` を各実装が直接呼び、claim の複製を持たない（`relay-agent/src/wt_allocate/mod.rs` L5 が「no local claim copy」と明記）。ワイヤ SSoT の原則を新しい経路でも崩していない。
  > 対象ファイル: `protocol/src/wt_ticket.rs`, `protocol/src/space_transport/`, `protocol/testdata/wt_ticket/`

**小計: +64 / -0 = +64点**

### client/shared-sim・client/client-core（Pure Rust 共有核）

- **SceneStore（CRDT）・Undo・LBVH・XPBD・Dual-AST 骨格・ID 空間・音声 DSP の共有核（継続）** `+29`
  > 前回値を据え置き。当日 shared-sim 376 + formula 統合 27 tests、client-core 29 tests PASS。
  > 対象ファイル: `client/shared-sim/src/`, `client/client-core/src/`

- **Formula カーネルを SoA の `CompiledFormulaProgram` と CSR の impulse 隣接表に落とし、定常 60Hz 経路でヒープ確保ゼロを計数アロケータで証明する（新規・s-909〜s-912）** `+3`
  > `formula_ir.rs` L1-12, L30-67 は式を「命令列・定数・入力参照」の並列配列にコンパイルし、`formula_impulse.rs` L1-13, L30-79 は impulse の伝播を CSR（オフセット配列 + 隣接配列）で持つ。`MAX_IMPULSE_STEPS_PER_TICK` で連鎖を打ち切り、Ring 1 書き込みはコンポーネントあたり毎秒 4 回（`effects.rs` L15）に抑える。`tests/formula_kernel_alloc.rs` は計数する `GlobalAlloc` を差し込み、ウォームアップ後の tick で確保回数が 0 であることを assert する。Resonite の ProtoFlux が実行時にノードグラフを辿るのに対し、データ指向でコンパイルして確保を測る作りは、`implementation.mdc` の DOD / SoA 規則をそのまま実証している。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/formula_ir.rs`, `client/shared-sim/src/dual_ast/kernel/formula_impulse.rs`, `client/shared-sim/tests/formula_kernel_alloc.rs`

- **Formula DSL（字句 → 構文 → 型検査 → 整形）と AST 差分の適用を、深さ上限と往復テストつきで用意した（新規・s-913 / s-914）** `+2`
  > `MAX_FORMULA_DSL_EXPR_DEPTH` で再帰の深さを止め、型検査で未解決参照を compile 前に落とす。整形 → 再解析の往復と、AST 差分を当てたあとの等価性を統合テストで固定する。ノードエディタとテキストの二面を同じ AST に寄せる土台。
  > 対象ファイル: `client/shared-sim/src/dual_ast/ast/formula_dsl/`, `client/shared-sim/src/dual_ast/diff/`, `client/shared-sim/tests/`

- **既定の剛体ソルバーとして AVBD を純 glam・`forbid(unsafe)` で実装し、保証と非保証を冒頭に表で書いた（新規・s-787〜s-815）** `+3`
  > `rigid_solver/avbd/mod.rs` L1-37 は「OBB / 球 / 地面、Augmented Lagrangian の双対更新 + ペナルティ、Coulomb 摩擦、非有限値は fail-closed」を保証し、「連続衝突判定・凸包・円錐」を非保証と明記する。広域判定は SAP（`narrowphase/broadphase.rs`）。Rapier は比較用の optional feature に留め（人の承認を `client/Cargo.toml` に記録）、既定の経路は外部依存を増やさない。2025 年の AVBD 論文を個人プロジェクトで既定ソルバーにまで持ち込んだ例は珍しい。並走の負債は weaknesses に別記。
  > 対象ファイル: `client/shared-sim/src/rigid_solver/avbd/`, `client/Cargo.toml`

- **コンポーネント登録表・役割（Logic / Visual / Physics）・物理パラメータの SSoT を shared-sim に置いた（新規）** `+1`
  > host / app / web-guest が同じ表を引き、役割の判定（Formula の書き込み先から Logic を除外するなど）を 1 か所で持つ。
  > 対象ファイル: `client/shared-sim/src/scene_store/components/catalog.rs`, `client/shared-sim/src/scene_store/components/roles.rs`

**小計: +38 / -0 = +38点**

## 技術評価層 — ホストユーザー端末

### client/host-server（Untrusted 計算ホスト）

- **編集レーン（Dual-auth・SoftLease・保護ロック・サブツリー ACL・`op_chain_hash`）・EditCommit 署名・FrameBridge・Interest・CrashPromote ほか（継続）** `+75`
  > 前回値を据え置き。当日 host-server 106 + 331 tests PASS。
  > 対象ファイル: `client/host-server/src/`

- **FrameDelta の publish を FlatBuffers ビルダーと AEAD バッファの再利用で回し、tick ごとの確保を減らした（新規・s-898 / s-899）** `+1`
  > 60Hz の署名・封緘・送信の経路で `FlatBufferBuilder` と暗号化バッファを tick 間で使い回す。`implementation.mdc` の「フレーム間でアロケーションを回さない」に沿う。
  > 対象ファイル: `client/host-server/src/network_worker/publish/mod.rs`, `client/host-server/src/host_loop/`

- **Context Radial の実体を「本人だけが触れる」区画として、編集レーンの ACL に 1 本の規則で足した（新規・s-888）** `+2`
  > `ContextRadialRoot` 配下への op は発行者の sub が一致しない限り拒否し、`trust-boundary.md` の op 別表にも反映した。UI の実体を共有シーンに置きながら他人に触らせない、という VR 共有空間で起きやすい問題（他人の HUD を掴める）を、UI 側ではなく権限の層で閉じている。Formula 経由の迂回は weaknesses に別記。
  > 対象ファイル: `client/host-server/src/edit/acl/`, `.workspace/0_doc/architecture/trust-boundary.md`

**小計: +78 / -2 = +76点**（マイナスは weaknesses 参照）

### client/app（体感・描画・UI エンドポイント）

- **Desktop / XR surface・Spatial Lens・Gizmo・音声クレート群・HostSupervisor・Inventory・Prefs Vault ほか（継続）** `+104`
  > 前回値を据え置き。当日 app 1,157 tests PASS（Windows 全件）。
  > 対象ファイル: `client/app/src/`, `client/audio-*`, `client/voice-*`

- **UIX（`world_ui`）を SoA・フレーム毎の確保なし・キャンバス単位の Layout / Visual dirty で組み、ドラッグ中は手元だけで揮発プレビューし離した瞬間に 1 回の `EditSetField` を送る（新規・s-866〜s-870）** `+3`
  > `world_ui/mod.rs` L1-19 が保証を表で書く。スライダーを動かすたびに編集を送らず、ローカルの揮発値で見せて確定時だけ台帳に書く設計は、帯域と `op_chain_hash` の膨張を同時に抑える。Resonite の UIX を、ネットワーク負荷の観点で一段整理した形。
  > 対象ファイル: `client/app/src/world_ui/`

- **Spatial Lens の参照つかみ・Hierarchy・共有 Inspector を Desktop と XR で同じモデルに寄せた（新規）** `+2`
  > 参照（EntityRef / ComponentRef）をレーザーで掴んで欄に落とす操作と、Hierarchy の絞り込み、Inspector の描画が `spatial_lens/extract/state/` の同じ状態機械を使う。
  > 対象ファイル: `client/app/src/spatial_lens/`

- **Formula のノードエディタを Lens に載せ、DSL と同じ AST を編集する（新規・s-912〜s-914）** `+2`
  > ノード面での編集が AST 差分として送られ、テキスト面と同じ型検査を通る。
  > 対象ファイル: `client/app/src/spatial_lens/`, `client/shared-sim/src/dual_ast/`

- **Dev Tool（Desktop）と ConeMesh を、非保証（XR は後続、円錐は描画のみで AVBD 非対応）を明記して入れた（新規・s-701 / s-926 / s-720）** `+1`
  > `dev_tool/mod.rs` L1-18 が対応面を限定し、ConeCollider は shared-sim のコンポーネントとしてだけ存在することを隠さない。
  > 対象ファイル: `client/app/src/dev_tool/`, `client/app/src/mesh/`

- **ブラウザ参加の `web-guest`（wasm）を、秘密を RAM に閉じ Gateway に渡さない形で組んだ（新規・x0158〜x0169）** `+3`
  > `web-guest/src/lib.rs` L1-40 は「`session_sk` はページの RAM にだけ置き、Gateway には PoP の署名しか渡さない」「T1（≤2 本）以外の帯域は持たない」を保証に書く。ネイティブ client と同じ `client-core` の空間転送を wasm にビルドし、ワイヤの解釈を分けない。VRChat / Resonite がブラウザ参加を持たないなかで、Untrusted な中継（Gateway）を前提に鍵を渡さない設計は筋が良い。
  > 対象ファイル: `client/web-guest/src/`, `client/client-core/src/`

- **ObjectRoot 単位の Grab と、共有 Canvas 上での「掴む」と「UI を押す」の両立（新規・s-735 / s-736 / s-885）** `+1`
  > Grab の対象を ObjectRoot に揃え、予測を MeshRenderer の子孫へ継承し、Canvas + BoxCollider + Grabbable の実体では掴み操作と UI 操作を取り合わないようにした。物理・Grab の投影 SSoT は s-729 で契約テストに固定。
  > 対象ファイル: `client/app/src/surface/`, `client/host-server/src/`

**小計: +116 / -0 = +116点**

## 技術評価層 — 転送・公開エッジ

### relay-server / edge / relay-agent / wt-gateway

- **WAN ACL・mTLS・拠点 CA・Allocation・帯域計測（継続）** `+27`
  > 前回値を据え置き。当日 relay-agent 55 tests（前回 46）PASS。
  > 対象ファイル: `relay-server/`, `relay-agent/`, `edge/`

- **wt-gateway を Apache-2.0・`forbid(unsafe)` で新設し、1-RTT 認証・認証前のバイト破棄・(sub, room_id) あたり T1 ≤2・revoke / lease 更新の `session_sk` PoP・内部トークンの定数時間比較を備えた（新規・x0156〜x015d）** `+4`
  > `wt-gateway/src/lib.rs` L1-49 が保証と非保証を書き、ticket 検証は protocol の共通関数、内部 API の認可は定数時間比較（`internal_http.rs` L101）。部屋の権限（world）と転送の CA（relay-agent `POST /v1/wt/allocate`）を分け、Gateway が奪われても部屋の権限は増えない。`--all-targets` の clippy と `vector-harness` テスト（当日約 59 tests PASS）、compose E2E 3 本（`wt-auth-world` / `wt-prod-gateway` / `wt-zenoh-push`）がある。ライセンス階層（① Apache-2.0）と `LICENSE` 配置も規則どおり。
  > 対象ファイル: `wt-gateway/src/`, `wt-gateway/LICENSE`, `.github/workflows/wt-*-compose.yml`

- **relay-agent の WT allocate を「ticket 検証 → CSR の room_id / wire_cap 束縛 → 署名」の順に組み、不一致は署名しない（新規・x0157）** `+2`
  > `wt_allocate/mod.rs` L1-16 が保証を列挙し、ゲスト証明書の CN を `alchemy-guest` に固定して WAN ACL の既存規則に乗せる。`jti` は監査ログに残すがメトリクスのラベルにはしない（カーディナリティ爆発を避ける）。
  > 対象ファイル: `relay-agent/src/wt_allocate/`

**小計: +33 / -1 = +32点**（マイナスは weaknesses 参照）

## 横断評価

### テスト戦略

- **プロパティ・ベクタ・fuzz・compose E2E・音声ベクタ・Windows / Ubuntu の二系統（継続）** `+49`
  > 前回値を据え置き。
  > 対象ファイル: `client/`, `protocol/`, `world-server/test/`, `.github/workflows/`

- **client ワークスペースのテストが Windows 全件で 2,482 passed / 0 failed に増え、前回の OS 依存の赤も消えた（新規）** `+2`
  > 前回（約 2,076 件・6 件失敗）から約 400 件増え、当日 `cargo test --workspace --no-fail-fast` は app 1,157（前回 995）、host-server 437（前回 373）、shared-sim 403（前回 277）、音声系 300 超を含めて全緑。W8 の修正自体ではなく、増えた件数と網羅を評価した。
  > 対象ファイル: `client/`

- **WebTransport 経路を compose E2E で 3 本（auth+world / 本番相当 Gateway / zenoh push）固定した（新規）** `+2`
  > ブラウザ参加の経路を、単体テストだけでなく実サービスを立てた E2E で `main` に乗せている。
  > 対象ファイル: `.github/workflows/wt-auth-world-compose.yml`, `.github/workflows/wt-prod-gateway-compose.yml`, `.github/workflows/wt-zenoh-push-compose.yml`

- **「確保ゼロ」を計数アロケータで assert するテストの型を作った（新規）** `+1`
  > 性能の不変条件を、ベンチの数字ではなく合否のあるテストにした。ほかのホットパス（FrameDelta publish、UIX）にも横展開できる。
  > 対象ファイル: `client/shared-sim/tests/formula_kernel_alloc.rs`

**小計: +54 / -2 = +52点**（マイナスは weaknesses 参照）

### 可観測性

- **Prometheus メトリクス・構造化ログ・監査ログ（継続）** `+13`
  > 前回値を据え置き。期間中のオーバーレイ再取得の打切りメトリクスは W13 の修正として数えた。
  > 対象ファイル: `client/host-server/src/metrics/`, `world-server/lib/world/`

**小計: +13 / -0 = +13点**

### エラーハンドリング

- **fail-closed の徹底・型つきエラー（継続）** `+9`
  > 前回値を据え置き。handover の fail-closed 化は W7 の修正として数えた。
  > 対象ファイル: `client/`, `world-server/lib/world/`

**小計: +9 / -0 = +9点**

### 変更容易性・保守性

- **保証単位のモジュール分割・ファサード・SSoT（継続）** `+14`
  > 前回値を据え置き。
  > 対象ファイル: `client/`, `world-server/lib/`

- **500 行の二層分割をリポジトリ全体（Rust / Elixir の本番 1,258 ファイル）に広げ、新規の 500 行超と既存の肥大化を CI で拒否する（新規・s-830〜s-847）** `+3`
  > W5 の対象（`system_ui`）だけでなく、host-server・shared-sim・world-server まで「フォルダ = 保証、ファイル = 振る舞い」で切り直し、本番の最大は 487 行になった（450〜500 行 27 件、100 行未満 445 件）。`check-pr-hygiene.sh` §4 で再発を機械的に止める。Bevy や Godot でも 2,000 行級のファイルは珍しくない中で、10 日でこの水準まで寄せてゲート化したのは平均を明確に上回る。
  > 対象ファイル: `.scripts/check-pr-hygiene.sh`, `client/`, `world-server/lib/`

**小計: +17 / -3 = +14点**（マイナスは weaknesses 参照）

### 開発者体験（DX）

- **ローカル CI（`ci.sh`）・compose・ルール群（継続）** `+10`
  > 前回値を据え置き。
  > 対象ファイル: `.scripts/`, `.cursor/rules/`

- **worktree 運用・スライス投入・PR キューのスクリプトと Issue フォーム（新規）** `+1`
  > `wt.ps1` / `slice-queue.ps1` / `pr-queue-pump.ps1` と `.github/ISSUE_TEMPLATE/` で、並行作業の手順を定型化した。
  > 対象ファイル: `.scripts/`, `.github/ISSUE_TEMPLATE/`

- **ExDoc と rustdoc をまとめて公開する Docs ワークフロー（新規）** `+2`
  > `@moduledoc` / `//!` に書いた保証・非保証を、そのまま読める文書として出す。`main` で緑。
  > 対象ファイル: `.github/workflows/docs.yml`

**小計: +13 / -0 = +13点**

### セキュリティ・配布可能性

- **鍵管理・署名検証・`cargo deny`・`hex.audit`・ライセンス階層（継続）** `+18`
  > 前回値を据え置き。当日 `cargo deny check advisories` は ok。
  > 対象ファイル: `client/deny.toml`, `*/mix.lock`

- **日次の依存監査ジョブ（新規）** `+1`
  > `daily-deps-audit.yml` が `schedule:` で `hex.audit` と `cargo deny` を回し、パスフィルタで `main` の赤が見落とされる前回の問題を構造で防ぐ。
  > 対象ファイル: `.github/workflows/daily-deps-audit.yml`

- **新規依存に「人の承認日」を `Cargo.toml` のコメントで残す（新規）** `+1`
  > `flatbuffers`（2026-12-21）、`rapier3d`、wt-gateway の `wtransport` / `jsonwebtoken` / `ureq` ほか（2026-12-13）。`guardrails.mdc` の「依存追加は人に回す」が実際に守られた証跡になる。
  > 対象ファイル: `protocol/Cargo.toml`, `client/Cargo.toml`, `wt-gateway/Cargo.toml`

**小計: +20 / -0 = +20点**

### プロジェクト全体設計

- **4 階層ライセンス・信頼境界・スライス運用・guardrails（継続）** `+27`
  > 前回値を据え置き。
  > 対象ファイル: `LICENSE`, `.workspace/0_doc/architecture/`, `.cursor/rules/`

- **PR 衛生 CI：PR 本文の `architecture/` 欄と実差分の一致、スライス frontmatter、ライセンス階層、500 行規則を 1 本のスクリプトで検査する（新規）** `+2`
  > `.scripts/check-pr-hygiene.sh` L1-20 と `ci-gate.yml` L327-354。前回「規則はあるが守られたか確かめる手段が無い」と書いた点を、テンプレートだけでなく機械検査まで進めた。W2 の修正を超えて、ライセンスと frontmatter まで同じ門に載せた部分を評価した。
  > 対象ファイル: `.scripts/check-pr-hygiene.sh`, `.github/workflows/ci-gate.yml`, `.github/pull_request_template.md`

- **集約ゲート `ci-gate` を ruleset の必須チェックにし、squash のみ・strict で `main` を守る（新規）** `+1`
  > 個別ワークフローのパスフィルタと必須チェックの食い違いを、集約ジョブ 1 本で解消した。
  > 対象ファイル: `.github/workflows/ci-gate.yml`

- **頻出レビュー指摘の学習ログ（`review-lessons.mdc`）と、CI で機械化できたら卒業させる運用（新規・#825）** `+1`
  > レビューの知見をルールに戻し、機械化したら消す、という循環を明文化した。AI がレビューも書く体制で、同じ指摘の再発を抑える仕組みとして筋が良い（テストコードの clippy 未検査はこのログの記述と食い違っており weaknesses に計上）。
  > 対象ファイル: `.cursor/rules/review-lessons.mdc`

**小計: +31 / -2 = +29点**（マイナスは weaknesses 参照）
