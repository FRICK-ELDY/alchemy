# Alchemy メモ — Frame デルタ（60Hz）の FlatBuffers 化・ゼロコピー移行：設計・実施計画書

* **種別**: `memo/` 設計＆実装分割（正本は各 [`../slices/wire-protocol/s-*`](../slices/wire-protocol/)）
* **日付**: 2026-12-21
* **関連アーキテクチャ**: [`../../0_doc/architecture/protocol.md`](../../0_doc/architecture/protocol.md) · [`../../0_doc/architecture/current/07_protocol.md`](../../0_doc/architecture/current/07_protocol.md) · [`../../0_doc/architecture/trust-boundary.md`](../../0_doc/architecture/trust-boundary.md)

---

## 1. 背景と目的

現行の `alchemy-protocol` はピア間ワイヤ契約すべてを Protobuf（`prost`）でエンコードしている。`RenderFrame`（`protocol/proto/render_frame.proto`）は 60Hz で配信されるホットパスであるにもかかわらず、以下のコピーおよびヒープアロケーションが毎フレーム発生している。

1. **デコード時の所有構造体確保**: `RenderFrame::decode` が毎フレーム `Vec<Entity>`・`Vec<u32>`・`Vec<u64>`・`Vec<VolatileVisualOverride>`・`Vec<u8>`（`host_sig`）を新規確保する。
2. **署名検証時の再シリアライズ**: `wire_crypto::verify_frame` が `frame.clone()` → `host_sig.clear()` → `encode_to_vec()` を毎回実行しており、受信側だけで「復号 → Protobuf デコード → クローン → 再エンコード」の多重コピーが発生している。
3. **AEAD 復号・封緘時の毎回確保**: `client/app/src/bus/wire.rs` の `open_zenoh_payload` や `client/host-server/src/room_aead.rs` が毎回 `Vec<u8>` を新規確保している（`audio_wire` では `wire_aead::open_into_current_or_prev` / `seal_into` で既に再利用バッファ化済み）。
4. **デルタとフルスナップショットの同居**: 60Hz デルタ（`…/frame*`）と低頻度フルスナップショット（`…/snapshot`、深いネストと `oneof` を持つ `SceneSnapshot` を内包）が同一の `RenderFrame` スキーマに同居している。

本計画では **Protobuf と FlatBuffers のハイブリッド運用基準** を明文化したうえで、最初の適用対象として **60Hz デルタ（`…/frame`・`…/frame/cell/*`・`…/frame/lod/*`）のみを FlatBuffers 化＋外側署名＋再利用バッファによるゼロコピー・ゼロアロケーション経路へ移行** する。

---

## 2. Protobuf vs FlatBuffers 選定基準（ゼロコピー必要性による仕分け）

「ゼロコピーにしたほうが良いか」を以下の 3 軸で判断し、全スキーマを機械的に置き換えるのではなく、効果が大きいホットパスのみ FlatBuffers 化する。

1. **頻度（Hz）と配列の有無**: 高頻度（60Hz 等）で流れ、内部に配列要素を持つか。
2. **固定長 `struct` 配列に落とせるか**: vtable を持たない固定長 `struct` の連続配列として表現でき、検証コスト `O(1)` 境界チェック＋高いキャッシュ局所性を得られるか。
3. **周辺境界との結合**: Elixir Port（`world-server` の `manifest-seal-hash` / `voice-report-intake`）や永続ハッシュ契約（`ManifestSeal`）と結合していないか。

| スキーマ（`protocol/proto/`） | 方針 | 根拠 |
|:---|:---|:---|
| `render_frame.proto`（**60Hz デルタ `…/frame*`**） | **FlatBuffers へ移行（本計画）** | 60Hz 高頻度かつ `Entity`・`VolatileVisualOverride` が固定長 `struct` 配列に綺麗に落ちる。Elixir 側は未参照で Rust（native / WASM）完結 |
| `render_frame.proto`（**`…/snapshot` / `SceneSnapshot`**） | **Protobuf 維持** | 低頻度かつ `nodes` / `components` / `props` の深いネスト＋`oneof` を持つ。`host-server` の `snapshot_cache` / `boot_resume` との結合を維持し移行リスクを抑える |
| `audio.proto`（`AudioFrame`） | **現状維持** | 50Hz だが `protocol/src/audio_wire/view.rs` に手書きゼロコピーパーサ＋`audio_hot_path_alloc` ゼロアロケーション経路が完成済みで移行リターンが小さい |
| `input_events.proto`（`InputEvent`） | **本計画では対象外（将来検討）** | 高頻度だが配列を持たず単一スカラー群。本計画の計測結果を踏まえ、必要なら別計画で外側署名／軽量化を検討 |
| `scene_manifest.proto` / `edit.proto` / `sim_state.proto` / `presence.proto` / `scrub.proto` / `zoning.proto` | **Protobuf 維持** | 低頻度、または `oneof`・ネスト構造・Elixir Port（`manifest-seal-hash`）との契約を重視 |

---

## 3. 設計原則（セキュリティ境界とゼロコピーの両立）

### 3.1 ドメイン分離付き外側署名エンベロープ（`[host_sig(64B) || domain_hdr(8B) || fb_payload]`）

- 同一の `host_key`（`SceneManifest.host_pub`）は `RenderFrame`（`…/snapshot`）・`PresenceState`・`SimState`・`EditCommit` にも署名しており、かつ `room_key` はルーム全参加者が共有する鍵であるため、悪意ある Guest による他種別のホスト署名済み平文の再封緘・注入（クロスプロトコルリプレイ）を防ぐ必要がある。
- したがって `audio_wire`（`AUDIO_FRAME_SIGN_DOMAIN`）や `wt_lease` の既存暗号ドメイン分離規約に揃え、AEAD 復号後の平文レイアウトを **必須で `[host_sig(64B) || domain_hdr(8B) || fb_payload]`**（固定ヘッダ計 72 バイト）に固定する。
  - `domain_hdr`: 固定 8 バイト ASCII ドメインタグ（例: `b"ALCHFD01"`）。
  - 署名対象: `&plain[64..]`（`domain_hdr(8B) || fb_payload`）。再シリアライズや `clone` なしで `vk.verify(&plain[64..], &sig)` を直接呼べる。
  - アライメント注記: Rust の `Vec<u8>` は 1 バイトアライメント保証だが、FlatBuffers Rust の固定長 `struct` は内部的に `[u8; N]`＋リトルエンディアン読み取りを行うためポインタアライメントに依存せず、Verifier が検査するのはバッファ先頭からの相対オフセットである。固定ヘッダを 8 の倍数（64 + 8 = 72B）に揃えることで、エンベロープ先頭に対する相対 8B 境界とキャッシュ整合性を保つ。
  - FlatBuffers バッファにも `file_identifier "ALFD"` を付与し、二重に種別を明示する。
- 送信側: 再利用 `FlatBufferBuilder`（`builder.reset()`）で `fb_payload` を構築 → 再利用平文バッファへ `[0; 64] || domain_hdr || fb_payload` を組み立て `&plain[64..]` へ 1 回 Ed25519 署名し先頭 64B に書き込み → `wire_aead::seal_into` で再利用暗号文バッファへ封緘する。
- 受信側（fail-closed 検証順）:
  1. `wire_aead::open_into_current_or_prev` で再利用バッファへ復号
  2. 長さ下限（`>= 72B`）および上限（`<= MAX_FRAME_BYTES`）検査
  3. `domain_hdr`（`&plain[64..72]`）完全一致検査
  4. **Verifier 前に** Ed25519 署名検証（`&plain[..64]` で `&plain[64..]` を検証）
  5. FlatBuffers Verifier（`root_with_opts` + `file_identifier "ALFD"`）＋`decode_limits`＋有限値／非ゼロ quat 検査
  6. 借用ビューのまま状態反映

### 3.2 固定長 `struct` 配列レイアウト（`fbs/frame_delta.fbs` 案）

```fbs
namespace alchemy.frame;

// 104 bytes, 8-byte aligned, no padding
struct EntityPose {
  id: uint32;
  holder: uint32;
  x: double;
  y: double;
  z: double;
  qx: double;
  qy: double;
  qz: double;
  qw: double;
  sx: double;
  sy: double;
  sz: double;
  r: float;
  g: float;
  b: float;
  a: float;
}

// 24 bytes, 8-byte aligned, no padding
struct VisualOverride {
  component_id: uint64;
  kind: uint32;
  v0: float;
  v1: float;
  v2: float;
}

table FrameDelta {
  tick: uint64;
  host_time_ms: uint64;
  sim_tick: uint64;
  scene_rev: uint64;
  redundancy: uint32;
  upserts: [EntityPose];
  removes: [uint32];
  acked_intent_seq: [uint64];
  visual_overrides: [VisualOverride];
}

file_identifier "ALFD";
root_type FrameDelta;
```

- `EntityPose`（104B）および `VisualOverride`（24B）はすべて 8B アライン・パディングゼロの固定長 `struct` 配列とし、vtable オーバーヘッドを排除する。
- `SceneSnapshot` フィールドは `FrameDelta` に持たせない（`…/snapshot` 専用の Protobuf `RenderFrame` 側へ分離）。

### 3.3 セキュリティ・品質ゲート・ライセンスの不変条件

- **`#![forbid(unsafe_code)]` との両立**: `protocol/src/lib.rs` は `#![forbid(unsafe_code)]` を宣言しており、`.github/workflows/rust-ci.yml` の `forbid-unsafe-roots` ジョブで CI 強制されている。一方 `flatc --rust` 生成コードは `unsafe impl flatbuffers::Follow` / `Push` / `SafeSliceAccess` を含むため、`protocol/` 自身の `#![forbid(unsafe_code)]` は緩めず、§5 の着手前ゲートで「生成コード専用クレート分離（`Apache-2.0`）」または「完全 Safe 代替」を人間判断で確定する。
- **500 行ルールとの両立**: `.scripts/check-pr-hygiene.sh` はテスト以外の全 `.rs` 新規ファイルを 500 行上限で fail-closed 検査する（`*_generated.rs` 除外なし）。生成コードをコミットする案 A では `flatc --rust --rust-module-root-file` により型単位ファイルへ自動分割して各ファイル 500 行以下を維持する（単一型で 500 行を超える場合は `build.rs` で `OUT_DIR` 生成する案 B へ切替え、`check-pr-hygiene.sh` は緩めない）。
- **`root_unchecked` 禁止**: 未信頼入力に対しては必ず `flatbuffers::root_with_opts`（明示 `VerifierOptions`：`max_tables` / `max_depth` / `max_apparent_size`）と `file_identifier` 検査を通す。
- **既存 `decode_limits` の完全継承**:
  - `MAX_FRAME_BYTES`（256 KiB）
  - `MAX_FRAME_UPSERTS`（4096）・`MAX_FRAME_REMOVES`（4096）・`MAX_VISUAL_OVERRIDES`（4096）
  - `acked_intent_seq.len() <= USER_ROOT_SLOTS_MAX`
  - `EntityPose.holder <= USER_ROOT_SLOTS_MAX`
  - 全数値フィールドの `is_finite()` および `quat` 非ゼロ（`n2 > 1e-24`）検査
- **Fuzz 継続**: `protocol/fuzz/fuzz_targets/decode_frame_delta.rs` と `.scripts/ci-fuzz.sh` 登録を追加し、`protocol-ci.yml` で未信頼バイト列に対するパニック・OOM・境界超過を継続検証する。
- **ライセンス境界**: `flatbuffers` クレートは `Apache-2.0` であり、`protocol/`（階層①：`Apache-2.0`）および `client/`・`wt-gateway/`・`relay-agent/` の各 `deny.toml` 規約と整合させる。

---

## 4. 依存関係とスライス一覧（1 PR = 1 スライス）

`main` を一度も壊さず、かつ人間承認待ちをボトルネックにしないため、**① 契約の並存追加（`s-897`・PIN 非バンプ）** と **② デルタ／スナップショット境界分離＆バッファ再利用準備（`s-898`・ワイヤ不変・`flatbuffers` 非依存で並行着手可）** を先行し、両方の完了後に **③ 60Hz デルタの一括切替＆`PROTOCOL_PIN` バンプ＆検証（`s-899`）** を実施する。

```mermaid
flowchart TB
  G["着手前ゲート（人間承認）<br/>flatbuffers 依存 + forbid(unsafe_code) 境界 + flatc 生成方式"]
  S1["s-897 #897<br/>Slice 1: protocol FlatBuffers FrameDelta 契約<br/>ドメイン分離外側署名 + Verifier + Fuzz + ゼロアロケーション（PIN 非バンプ）"]
  S2["s-898 #898<br/>Slice 2: デルタ / Snapshot 境界整理<br/>+ open_into / seal_shared_into / 借用適用準備（ワイヤ不変・並行可）"]
  S3["s-899 #899<br/>Slice 3: 60Hz …/frame* の FlatBuffers 一括切替<br/>+ PROTOCOL_PIN バンプ（world 同期含む）+ E2E / ベンチ / architecture 更新"]

  G --> S1
  S1 --> S3
  S2 --> S3
```

| 順 | スライス | Issue | 目的 | 主変更境界 | 依存 |
|:---|:---|:---|:---|:---|:---|
| 1 | [s-897](../slices/wire-protocol/s-897-frame-delta-flatbuffers-protocol.md) | [#897](https://github.com/FRICK-ELDY/alchemy/issues/897) | `FrameDelta` スキーマ・ドメイン分離外側署名・Verifier・Fuzz・ゼロアロケーション検証テストを並存追加（PIN 非バンプ） | `protocol/`（＋承認時生成クレート） · `.scripts/ci-fuzz.sh` · `.github/workflows/protocol-ci.yml` · `architecture/current/07_protocol.md` | —（要: 人間承認ゲート） |
| 2 | [s-898](../slices/wire-protocol/s-898-frame-delta-snapshot-split-and-buffer-reuse.md) | [#898](https://github.com/FRICK-ELDY/alchemy/issues/898) | `open_zenoh_payload_into` / `seal_shared_into`・`scene/` 借用適用インターフェース・`web-guest` 経路分離の整備（ワイヤ不変） | `client/app/src/{bus,scene}/` · `client/host-server/src/{room_aead.rs,network_worker/}` · `client/web-guest/src/` | —（`s-897` と並行可） |
| 3 | [s-899](../slices/wire-protocol/s-899-frame-delta-flatbuffers-cutover.md) | [#899](https://github.com/FRICK-ELDY/alchemy/issues/899) | 60Hz `…/frame*` の FlatBuffers 一括切替・`PROTOCOL_PIN` バンプ（`world-server` 同期含む）・全コンシューマ（`trust-probe`・`e2e-probe`・`web-guest` 含む）＆E2E 緑化・ベンチ計測・`architecture/` 正本更新 | `protocol/` · `world-server/` · `host-server/` · `client/app/` · `client/web-guest/` · `client/trust/` · `client/e2e-probe/` · `architecture/` | s-897, s-898 |

PR 時は [`pr-workflow.mdc`](../../../.cursor/rules/pr-workflow.mdc) / [`ship-feature`](../../../.cursor/skills/ship-feature/SKILL.md) に従う。進捗は各スライスの `status` のみ更新する。

---

## 5. 着手前ゲート（Guardrails・人間承認事項）

[`guardrails.mdc`](../../../.cursor/rules/guardrails.mdc) に従い、Slice 1（[s-897](../slices/wire-protocol/s-897-frame-delta-flatbuffers-protocol.md)）実装着手前に以下の人間承認を得る（なお [s-898](../slices/wire-protocol/s-898-frame-delta-snapshot-split-and-buffer-reuse.md) は `flatbuffers` 非依存のため本承認を待たずに先行着手可能）。

1. **新規依存クレート追加**: `flatbuffers`（`Apache-2.0`）追加と、`client/`・`wt-gateway/`・`relay-agent/` の `Cargo.lock` / `deny.toml` 整合の承認。
2. **`#![forbid(unsafe_code)]` との両立方式の採択**:
   - **方式 1（推奨・FlatBuffers 採択）**: `protocol/src/lib.rs` の `#![forbid(unsafe_code)]` と `forbid-unsafe-roots` CI ゲートを維持したまま、`flatc --rust` 生成コードのみを隔離する極小サブクレート（例: `protocol/fb/`、`Apache-2.0` — `protocol/` 配下に置くことで `protocol/*Cargo.toml` ライセンス境界検査および `protocol/**` CI トリガーの対象内に収め、`forbid-unsafe-roots` 対象外の位置づけを明示承認）を新設し、`protocol/` 本体は安全なラッパ経由でのみ公開する。
   - **方式 2（代替・`unsafe` ゼロ維持）**: FlatBuffers の採用を見送り、`audio_wire/view.rs` と同様の完全 Safe Rust（`#![forbid(unsafe_code)]`）による固定長リトルエンディアン構造化ビュー形式を `protocol/` 内に実装する。
3. **スキーマコード生成方式の決定（方式 1 採択時）**:
   - **案 A（推奨）**: `protocol/fbs/frame_delta.fbs` を正本とし、`flatc --rust --rust-module-root-file` で型単位に分割生成したファイル（各 500 行以下）をコミットし、`protocol-ci.yml` で `flatc` 再生成との差分ゼロを検証する。
   - **案 B**: `build.rs` から `flatc` を起動して `OUT_DIR` へビルド時生成する（単一型ファイルが 500 行を超える場合のフォールバックにもなる。CI・ローカル双方の `flatc` 供給整備が必要）。

---

## 6. 非保証（本計画全体）

- `…/snapshot`（`SceneSnapshot` 内包）・`SceneManifest`・`EditProposal` / `EditCommit`・`SimState`・`PresenceState`・`AudioFrame`・`InputEvent` の FlatBuffers 化
- `wt-gateway` 内部でのフレーム復号・検査（引き続き opaque 中継のみ）
- 旧 `PROTOCOL_PIN`（Protobuf デルタ）と新 `PROTOCOL_PIN`（FlatBuffers デルタ）の実行時デュアルプロトコル同時運用（切替後は Manifest / Presence 入口で旧ピンを fail-closed 拒否）
- クライアント内部の `WorldView`（`HashMap` → SoA 刷新等）や Zenoh `ZBytes` レイヤ自体のゼロコピー化（受信境界の `open_into`〜FlatBuffers 適用までを対象）
- 認証・認可・AEAD・Ed25519 署名検証・`decode_limits`・Verifier・`forbid(unsafe_code)`・`check-pr-hygiene.sh`・ライセンス境界の緩和

---

← [`README.md`](../README.md) · [`protocol.md`](../../0_doc/architecture/protocol.md)
