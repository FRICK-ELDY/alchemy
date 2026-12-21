# Alchemy 第2評価者 — 具体的な提案（2026-12-12）

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すれば価値を高める。総合点には足さない |

既存契約の不備を直す項目は [弱み](gpt-specific-weaknesses-2026-12-12.md) に置いた。ここでは、新しい能力や保証水準を提案する。

## 運営側コア

### auth-server・assets-server

- **業務データを共有せずに主体のライフサイクルを伝える** `0`
  > グループと本格運用を進めるなら、用途別の小さい claim と短命キャッシュ、あらかじめ決めた失効伝達を持つ。グループ一覧や個人情報を JWT に押し込まない。参考: [OIDC](https://openid.net/specs/openid-connect-core-1_0.html)、[Keycloak](https://www.keycloak.org/)。現行の S2S と短命アクセスで先に運用する選択も妥当。
  > 対象ファイル: `auth-server/lib/auth/token.ex`、`auth-server/lib/auth_web/router.ex`
- **内容アドレスを活かすアセット移送・運用鍵管理** `0`
  > VCS の negotiate／push を起点に、clone／fetch・参照閉包の完全性・転送の再開を足す。Origin Cert の本番鍵運用は VCS から独立した配布／更新と検証者の移行を用意する。参考: [Git protocol v2](https://git-scm.com/docs/protocol-v2)。私有検疫アルゴリズムは OSS に入れない。
  > 対象ファイル: `.workspace/0_doc/architecture/assets-server.md:26,147`、`assets-server/lib/assets/vcs/`

### world-server

- **検証済み候補からの CrashPromote と段階的な連合** `0`
  > 現時点の旧ホスト照会に加え、保持を明示した生存ピアから有界に候補を回収し、既知の room／epoch／署名／chain と照合する。最初は single-operator の引継ぎを測定し、後で連合ポリシーを分ける。参考: [Matrix](https://spec.matrix.org/latest/server-server-api/) の不変イベントとサーバー間境界。ライブ物理の正当性を検証する提案ではない。
  > 対象ファイル: `client/host-server/src/main.rs:1384-1412`、`client/host-server/src/sim_state.rs:602-660`、`.workspace/0_doc/architecture/overview.md:117`

**小計: +0 / -0 = 0点**

## 共通契約・シミュレーション

### protocol・shared-sim

- **異版契約の回帰を日常運用に組み込む** `0`
  > N1 の修正とは別に、前リリースの golden バイトと、現行の Manifest／Frame／Edit／SimState を両方向に照合するテストを継続ゲートにする。配布タグから署名・デコードの契約を引けるようにし、wasm の型チェックだけに互換性を委ねない。参考: [Buf Breaking Rules](https://buf.build/docs/breaking/rules/)。
  > 対象ファイル: `protocol/proto/`、`protocol/src/wire_crypto.rs`、`.github/workflows/protocol-ci.yml`
- **現行の ID を壊さず 3層 ID の永続化を試す** `0`
  > 保存用 ID を不変とし、現行 `u32` は互換 adapter 越しに運ぶ。旧 Save／Undo／複製を小さい fixture にし、読み書きの片方だけ変えない。参考: [Bevy Entity](https://docs.rs/bevy/latest/bevy/ecs/entity/struct.Entity.html) の実行 ID と永続データの区別。
  > 対象ファイル: `client/shared-sim/src/ids.rs:40-85,179-224`、`protocol/proto/edit.proto`

**小計: +0 / -0 = 0点**

## ホストユーザー端末

### host-server・client/app・client-core

- **共同編集の高 RTT と引継ぎを運用に近い条件で測る** `0`
  > 2人での同時編集、Save と Late Join を跨ぐ移譲、Deque の取りこぼしからの増分復旧を一連にし、未保存／未確認／拒否から再操作できることまで観察する。参考: [Godot multiplayer](https://docs.godotengine.org/en/stable/tutorials/networking/high_level_multiplayer.html) の権威境界。完全自動移譲や 0 秒停止は約束しない。
  > 対象ファイル: `client/host-server/src/host_loop.rs`、`client/host-server/src/sim_state.rs`、`client/client-core/src/pending_edits.rs`
- **WASM のコンパイルから実際の端末適応へ** `0`
  > `Clock`／`SpaceTransport` 契約へ最小のブラウザ adapter を実装し、実機レンダラの前に編集ロジック・タイマー・切断復旧を同じ fixture で実行する。Android／Quest でも同じ核を呼べるかを個別に測る。参考: [Bevy Web](https://bevy.org/examples/)。独立 launcher の復活は前提にしない。
  > 対象ファイル: `client/client-core/src/{clock,transport}.rs`、`.github/workflows/rust-ci.yml:172-192`

**小計: +0 / -0 = 0点**

## 転送・公開エッジ

### relay-server・relay-agent・edge

- **名前空間別に配信予算を可視化** `0`
  > 実測した CCU／帯域／接続待ちを Relay 単位で集計し、上限超過時の新規割当抑制を検討する。prod と hermetic の ACL は意図した差分だけを機械比較し、Tap／テレメトリには機微情報を出さない。参考: [Zenoh](https://zenoh.io/) のルータ運用と名前空間。
  > 対象ファイル: `relay-server/config.wan.json5`、`relay-server/config.wan.e2e.json5`、`relay-agent/src/lib.rs`

**小計: +0 / -0 = 0点**

## 横断評価

### テスト・可観測性・配布

- **実機と性能の基準点を固定する** `0`
  > 既存の記録専用負荷計測を起点に、COW 更新量、Material 槽増加、60Hz の余裕、実 HMD 音声の口→耳遅延を分けて記録する。同じランナー／機種で p95 と上限を先に定義し、安定した測定だけ回帰ゲートへ昇格する。参考: [Criterion.rs](https://bheisler.github.io/criterion.rs/book/) と [OpenXR CTS](https://github.com/KhronosGroup/OpenXR-CTS)。
  > 対象ファイル: `.github/workflows/voice-load-e2e.yml`、`client/app/src/scene/gpu.rs`、`client/shared-sim/src/scene_store/snapshot.rs`
- **事前配布からインストール検証・供給網へ** `0`
  > ZIP 内整合性の確認、クリーン Windows での初回起動・更新と巻戻し、成果物の来歴証明を段階導入する。参考: [SLSA Provenance](https://slsa.dev/spec/v1.1/provenance)。Optional Profile の market／billing は別事業境界で対象外。
  > 対象ファイル: `.github/workflows/windows-release.yml`、`client/app/src/host_supervisor.rs`

**小計: +0 / -0 = 0点**

**提案合計: 0点（10項目）**
