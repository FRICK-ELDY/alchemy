# Alchemy 第2評価者 — 具体的な提案（2026-12-22）

| 点数 | 基準 |
|:---:|:---|
| 0 | 現時点では存在しないが、実装すれば価値を高める。総合点には足さない |

既存契約の不備を直す項目は [弱み](gpt-specific-weaknesses-2026-12-22.md) に置いた。ここでは、新しい能力や保証水準を提案する。

## 運営側コア

### auth-server・assets-server

- **業務データを共有せずに主体のライフサイクルを伝える** `0`
  > グループと本格運用を進めるなら、用途別の小さい claim と短命キャッシュ、あらかじめ決めた失効伝達を持つ。グループ一覧や個人情報を JWT に押し込まない。参考: [OIDC](https://openid.net/specs/openid-connect-core-1_0.html)、[Keycloak](https://www.keycloak.org/)。
  > 対象ファイル: `auth-server/lib/auth/token.ex`、`auth-server/lib/auth_web/router.ex`
- **内容アドレスを活かすアセット移送・運用鍵管理** `0`
  > VCS の negotiate／push を起点に、clone／fetch・参照閉包の完全性・転送の再開を足す。Origin Cert の本番鍵運用は VCS から独立した配布／更新を用意する。参考: [Git protocol v2](https://git-scm.com/docs/protocol-v2)。私有検疫アルゴリズムは OSS に入れない。
  > 対象ファイル: `.workspace/0_doc/architecture/assets-server.md`、`assets-server/lib/assets/vcs/`

### world-server

- **検証済み候補からの CrashPromote と段階的な連合** `0`
  > 旧ホスト照会に加え、保持を明示した生存ピアから有界に候補を回収し、既知の room／epoch／署名／chain と照合する。HostSupervisor が `ALCHEMY_EXPECTED_OP_CHAIN_HASH` を注入する本番結線もここに含める。ライブ物理の正当性を検証する提案ではない。
  > 対象ファイル: `client/host-server/src/boot_resume.rs:296-358`、`client/app/src/host_supervisor/mod.rs`、`.workspace/0_doc/architecture/client.md:49`
- **CoEditor の本番付与** `0`
  > host 側の CoEditor 判定と否定系テストはある。world の `editor` role / `co_editor_subs` 付与と Permissions UI が繋がると、共同編集の実効権限が Privileged 以外へ広がる。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md:121`、`.workspace/0_doc/architecture/client.md:51`

**小計: +0 / -0 = 0点**

## 共通契約・シミュレーション

### protocol・shared-sim

- **異版契約の回帰を日常運用に組み込む** `0`
  > 今回の PIN golden に加え、前リリースの Manifest／Edit／SimState／FrameDelta を配布タグから引けるようにする。参考: [Buf Breaking Rules](https://buf.build/docs/breaking/rules/)。
  > 対象ファイル: `protocol/tests/render_frame_pin_compat.rs`、`.github/workflows/protocol-ci.yml`
- **現行の ID を壊さず 3層 ID の永続化を試す** `0`
  > 保存用 ID を不変とし、現行 `u32` は互換 adapter 越しに運ぶ。CreateNode の host 採番を維持したまま、Save／Undo／複製の fixture を先に固定する。参考: [Bevy Entity](https://docs.rs/bevy/latest/bevy/ecs/entity/struct.Entity.html)。
  > 対象ファイル: `client/shared-sim/src/ids/mod.rs`、`client/app/src/surface/desktop/app_frame/spatial_lens_actions.rs:148-165`
- **Formula Ring 1 の許可帯をスキーマで固定する** `0`
  > 弱み N2 の修正後も、グラフが書いてよい ComponentKind / field 帯をレジストリに持ち、未知帯は tick 時に捨てる。ProtoFlux 相当の全面開放は後段でよい。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/effects.rs`、`client/host-server/src/live_edit/snapshot.rs:197`

**小計: +0 / -0 = 0点**

## ホストユーザー端末

### host-server・client/app・client-core

- **共同編集の高 RTT と引継ぎを運用に近い条件で測る** `0`
  > 2人での同時 Formula 編集、Save と Late Join を跨ぐ移譲、EditCommit 欠落からの増分復旧を一連にし、未保存／拒否から再操作できることまで観察する。参考: [Godot multiplayer](https://docs.godotengine.org/en/stable/tutorials/networking/high_level_multiplayer.html)。
  > 対象ファイル: `client/host-server/src/edit/formula_collab_tests.rs`、`client/host-server/src/host_loop/`
- **Dev Tool の XR 結線と Common Tools への移行** `0`
  > Desktop MVP の状態機械を XR 入力へ繋ぎ、評価対象外の s-933 以降で Common Tools 基盤へ載せる。Create New ウィザードや Destroy 一式は後段でよい。
  > 対象ファイル: `client/app/src/dev_tool/mod.rs`、`client/app/src/surface/xr/core/frame/context_step.rs:214`
- **WASM のコンパイルから実際の端末適応へ** `0`
  > Web Guest の狭い入室の先に、編集ロジック・切断復旧を同じ fixture で回す。公開 Wasm 配布とブラウザ CI は保証表どおり後段。参考: [Bevy Web](https://bevy.org/examples/)。
  > 対象ファイル: `client/web-guest/`、`.github/workflows/rust-ci.yml:225`

**小計: +0 / -0 = 0点**

## 転送・公開エッジ

### relay-server・relay-agent・wt-gateway・edge

- **名前空間別に配信予算を可視化** `0`
  > 実測した CCU／帯域／接続待ちを Relay 単位で集計し、上限超過時の新規割当抑制を検討する。参考: [Zenoh](https://zenoh.io/) のルータ運用。
  > 対象ファイル: `relay-server/config.wan.json5`、`wt-gateway/src/metrics.rs`
- **Gateway 侵害時の durable revoke outbox** `0`
  > 現行の best-effort revoke に、world 側の永続 outbox と再送を足す。保証表が既に非保証としている項目の次段。
  > 対象ファイル: `.workspace/0_doc/architecture/trust-boundary.md:55`、`wt-gateway/src/revoke.rs`

**小計: +0 / -0 = 0点**

## 横断評価

### テスト・可観測性・配布

- **実機と性能の基準点を固定する** `0`
  > Formula tick、AVBD 積み上げ、Dual Editor の 3 ドロー、Web Guest の WT 往復を分けて記録する。同じランナーで p95 を先に定義し、安定した測定だけ回帰ゲートへ昇格する。参考: [Criterion.rs](https://bheisler.github.io/criterion.rs/book/)。
  > 対象ファイル: `client/shared-sim/src/dual_ast/kernel/`、`client/app/src/dual_editor/`、`.github/workflows/voice-load-e2e.yml`
- **事前配布からインストール検証・供給網へ** `0`
  > ZIP 内整合性、クリーン Windows での初回起動、成果物の来歴証明を段階導入する。参考: [SLSA Provenance](https://slsa.dev/spec/v1.1/provenance)。
  > 対象ファイル: `.github/workflows/windows-release.yml`
- **Auto update 用トークンの運用を決める** `0`
  > 弱み N4 の解消後も、BEHIND な auto-merge PR の更新失敗を人が見るダッシュボードか通知に載せる。
  > 対象ファイル: `.github/workflows/auto-update-branch.yml`

**小計: +0 / -0 = 0点**

**提案合計: 0点（15項目）**
