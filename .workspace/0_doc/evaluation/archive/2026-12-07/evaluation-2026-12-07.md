# Alchemy — 総合評価レポート（まとめ / 2026-12-07）

- **評価日**: 2026-12-07
- **種別**: 8回目（前回まとめ: [archive/2026-12-02](archive/2026-12-02/evaluation-2026-12-02.md)）
- **評価対象**: `85d06e2`（fix(voice) #497 直後）。`main`（`5194ee1`、#510 マージ後）と評価対象のツリーは同一。前回 `1e4937e` から **282 コミット**（x010d〜x0154、#352〜#509）、514 ファイル・+70.1k / -6.5k 行
- **第1評価者**: [Claude Opus 5.5](opus/opus-evaluation-2026-12-07.md) — **+553 / -7 = +546**
- **第2評価者**: [GPT-6.2 Sol](gpt/gpt-evaluation-2026-12-07.md) — **+96 / -13 = +83**
- **まとめ採用**: **+122 / -15 = +107**
- **詳細統合**: [強み](specific-strengths-2026-12-07.md) · [弱み](specific-weaknesses-2026-12-07.md) · [提案](specific-proposals-2026-12-07.md) · [改善計画](improvement-plan-2026-12-07.md)

> 第2評価者のモデルを GPT-5.6 Sol から **GPT-6.2 Sol** に変更して実施した（`evaluation.mdc` の第2評価者節を更新）。評価者（モデル）が変わったため、GPT の正味（前回 +88）と直接比べられない。

---

## ひとことで言うと

**前回まとめの弱点 10 件のうち 7 件はコードで閉じた（残り 3 件は部分解消）。この 5 日間で伸びたのは音声の安全設計（署名・門番・通報の帰属・RAM のみのリング・未成年の遮蔽）で、これは VRChat / Resonite が運営の裁量で処理している領域を検証可能な形にしている。一方、新しく作った Custom 接続が既定で平文 HTTP に展開される点は、資格情報を平文で送る穴（-2）であり、前回の XR キーボードと同種の経路の問題として最優先で塞ぐべき。**

---

## スコアの扱い（合意・相違・採用）

| | プラス | マイナス | 正味 |
|:---|---:|---:|---:|
| 第1（Opus 5.5） | +553 | -7 | **+546** |
| 第2（GPT-6.2 Sol） | +96 | -13 | **+83** |
| **まとめ採用** | **+122** | **-15** | **+107** |

### なぜ差が出たか

| 軸 | Opus | GPT | まとめの判断 |
|:---|:---|:---|:---|
| プラスの幅 | 継続項目を据え置いて再掲（+553） | 検証境界に絞る（+96） | GPT を基盤に、Opus の新規項目で GPT が重ねていないものを加算 |
| マイナスの焦点 | Custom 平文 -2・UI 肥大 -1・ローカル CI の fixture -1・地図 -1 | 通報削除 -2・OpenSSL -2・Ash 監査 -2・despawn 収束 -2 | 両者の union。相違は W4・W11 を中間値、W3 は GPT の値 |
| 姿勢 | 「前回の穴は閉じた。新しい経路と周辺が遅れている」 | 「成功した遠隔書込の後の部分失敗の収束が弱い」 | **両立**。新規の穴はどちらも拾い、互いに補完した |

採用正味 **+107** は、前回まとめの採用正味（約 +144、`archive/2026-12-02/evaluation-2026-12-02.md`）より低い。理由は次の二つ。(1) 今回は新規マイナス（Custom 平文・通報の削除再試行など）を採用した。(2) プラス採用は GPT の検証済みの基盤点を土台にし、Opus の継続項目を再掲していない。前回と同じ基準では比較しにくい。正味では Opus が +492 → +546 と上がり、GPT は +88 → +83 と微減（評価者のモデルも変わっている。GPT のプラス点は +96 で前回と同じ）。

---

## ローカル CI（双方＋親エージェント追試）

| ターゲット | Opus | GPT | まとめ |
|:---|:---|:---|:---|
| client（fmt・clippy・build・test） | 初回 FAIL（サンドボックスの一時 target で libopus の cmake が失敗）→ `CARGO_TARGET_DIR=client/target` で **PASS（1712、0 fail、2 ignored）** | PASS（1712） | **PASS（環境起因）** |
| protocol | PASS（165） | PASS（184） | **PASS**（件数の差の原因は未確認。両者とも全件通過） |
| relay-agent | 31/32（OpenSSL 3.2.3 が `-not_before` 非対応・環境） | 31/32（同左） | **FAIL（環境 + 記載ずれ・W3）** |
| auth | 診断実行で 200 PASS、`hex.audit` FAIL（ash 3.39.1 の LOW 勧告） | CI FAIL（同 hex.audit）・個別 200 PASS | **FAIL（依存・W4）** |
| world | 診断実行で **437 中 3 FAIL（`protocol/testdata` 不在）**、hex.audit FAIL | 個別 437 中、fixture をマウントすると PASS。CI は hex.audit で停止 | **FAIL（コード側の parity 崩れ・W5 ＋依存・W4）** |
| assets | PASS（251） | PASS（251） | **PASS** |
| shared/alchemy_* | PASS（18/9/7） | PASS（34） | **PASS** |
| prod compose config・WAN ACL 静的検査 | PASS | PASS | **PASS** |
| `ci.sh all` 一発 | **FAILED** | 未実行（個別） | **FAILED**（内訳: 環境 2・依存 1・コード 1） |
| Compose E2E・WAN 実機・音声実機・fuzz | 未実行（GitHub Actions の当日 main で E2E Compose success を確認） | 未実行 | **未実行（ローカル）**。Rust CI 8 ジョブ・E2E Compose は当日 main で success |

> 失敗の大半は「ローカル Docker・Windows 環境」と「GitHub Actions（Linux ホスト）」の差に由来する。コード側の失敗は world の fixture 3 件のみ（relay-agent の 1 件は OpenSSL の環境要因として分類）。依存アドバイザリ（ash）は、悪用経路が無いことを確認したうえで、人の承認を要する更新として扱う。

---

## ブロック別講評（統合）

| ブロック | 採用読み | 合意 |
|:---|:---|:---|
| auth-server | ToS 版の JWT 上限、年齢区分の申告ベース化、二段 RL。Dispatcher のタイマーは 1 本に固定 | 合意 |
| assets-server | 前回から変化は小さい。CAS 読取障害の分類が残る | 合意（GPT は -1） |
| world-server | 最も伸びたブロック。音声通報 API と接続監査が 5 原則を満たす。通報の削除再試行が穴 | 合意（GPT は通報削除 -2 を採用、Opus は +86） |
| protocol | 音声ワイヤの canonical bytes と無確保受信。最も安定した層 | 合意 |
| shared-sim | SparseSet の不具合修正（#504）、LBVH・Scene Store は健全。投影間の同期コストは残る | 合意 |
| host-server | kick 後の追い出し、揮発スクラブ、固定 60/30Hz 分離。despawn の収束経路が残る | 相違（W11 は中間 -1） |
| client/app | 音声安全帯（DSP・リング・バス・遮蔽）が大きく伸びた。Custom 平文は新規の -2。`system_ui/mod.rs` の肥大は継続 | 合意（Custom 平文は Opus の発見を採用） |
| launcher | 退役。HostSupervisor に移譲済みの機能のみ評価 | 合意 |
| relay / edge | 音声 ACL の厳密な族。relay-agent の OpenSSL 要件は記載と実行時検査が追いつかない | 合意（W3 は GPT の -2 を採用） |
| 横断 | 評価駆動と音声 E2E が強い。地図（`current/`）・前提ツールの文書・CI fixture の parity が遅れている | 合意 |

---

## 前回からの変化（解決確認）

### 前回まとめ（採用）の弱点

| 前回弱点 | Opus | GPT | まとめ |
|:---|:---|:---|:---|
| XR SendInput の資格情報経路（-3） | closed | closed | **closed**（秘密欄は直接書込みに限定、注入は前景 HWND 確認） |
| Dispatcher のタイマー増殖（-2） | closed | closed | **closed**（`:kick` は schedule しない、タイマー 1 本） |
| kick × active host（-2） | closed | closed | **closed**（deny + rotate と同じ CAS で lease・claim・overlay を消す） |
| despawn の SceneStore 分岐（-2） | closed | partial（-2） | **partial（-1）**。補償は入ったが Reject 後の正本再取得が無い（W11） |
| Verifier / overview の Spot-Check 期待（-2） | closed | closed | **closed**（`RippleEngine` へ改名・B 案の文書） |
| lod / edit E2E（-1） | closed | closed | **closed**（trust-probe が配送を観察） |
| coordinator 肥大（-1） | partial | partial | **partial（-1）**（W6） |
| 4 系統の状態並走（-1） | partial | open | **partial（-1）**（W7。写しの計測と期日は入った） |
| auth / world の CI ボリューム（-1） | closed | closed | **closed**（CI 専用ボリューム。当日の失敗は別原因） |
| trust-boundary の kick・outbox 行（-1） | closed | closed | **closed** |

**集計（前回まとめ・重複なし 10 件）: closed 7 / partial 3 / open 0**

### 自系統（第1・第2それぞれの前回 weaknesses）

- Opus（前回 9 件・-12）: closed 7 / partial 2 / open 0
- GPT（前回 5 件・-8）: closed 3 / partial 2 / open 0

---

## 新規の指摘（今回採用した主なもの）

| 採用 | 項目 | 出典 |
|:---|:---|:---|
| -2 | Custom 接続がスキーム無しの非ループバック入力も既定で平文 `http://` に展開（W1） | Opus |
| -2 | 通報の遅延書込の後始末で、削除失敗時に追跡が消える（W2） | GPT |
| -2 | relay-agent の OpenSSL 3.4+ 要件が実行時の互換性で追いつかない（W3） | GPT（Opus の DX 指摘は W12 に計上） |
| -1 | 固定 Ash の依存監査が赤（W4・人に回す） | 両者（重みは中間） |
| -1 | world の音声ベクタテストがローカル Docker で必ず 3 件失敗（W5） | 両者 |
| -1 | 現行地図に音声帯が無い（W8）・保証表の非保証と実装のずれ（W9） | Opus・GPT |
| -1 | CAS 読取障害を欠損と区別できない（W10） | GPT |
| -1 | cmake・libasound2-dev が README に無い（W12） | Opus |

---

## 次にやるべきこと（トップ5）

詳細は [improvement-plan-2026-12-07.md](improvement-plan-2026-12-07.md)。

1. **Custom 接続の平文既定をやめる**（W1・ループバック以外は https 既定、平文は明示確認）
2. **通報証拠の削除再試行**（W2・削除失敗時の墓標と再試行の永続化）
3. **ローカル CI を緑に戻す**（W5 の fixture マウント・W4 の Ash 更新は人の承認を経て）
4. **OpenSSL・cmake の前提を文書と起動時検査に揃える**（W3・W12）
5. **オーバーレイ脱スポーンの収束と UI 状態の分割**（W11・W6）

---

## 同種 OSS 比較（統合）

| 軸 | 比較 | 所見 |
|:---|:---|:---|
| 音声モデレーション | VRChat・Discord | 送信者の署名と world の発行台帳の両方で帰属を検証できる。部分欠落も `:partial` と明示する点で検証可能性が高い |
| 聴覚安全・迷惑行為 | VRChat Safety・Resonite の音量 | 最終段リミッタ・AEAD 前の Fast Discard・未成年は無効化できない遮蔽。既定で安全側。AEC / ML ノイズ抑制は未実装 |
| 年齢区分 | VRChat の年齢確認・Roblox | 申告ベースで証明はしない（明記）。auth → world → relay → client の 4 層で fail-closed |
| 輸送セキュリティ | Element・Mastodon クライアント | Official は TLS 固定だが、Custom の平文既定は両者に劣る（W1） |
| 信頼モデル | Resonite・VRChat | B 案（ライブは host 信頼・波及は world 検証）を名前と商用境界の文言まで揃えた |
| XR テスト | Godot XR Tools・Meta XR Simulator | バックエンド非依存のフレームコアとエミュレータで HMD 無しの回帰を可能にした |
| 音声 | Mumble・WebRTC | ジッタバッファ・VAD/DTX・Opus の構成は Mumble に近い規模。無確保をテストで固定している点は厳密 |

> 比較は設計と保証の範囲に限る。同一条件でのベンチマークは行っていない。

---

## 評価の前提

- 旧 Elixir 権威実行前提は使っていない。
- 目標のみの機能（音声 P2P・AEC・verifier の実エンジン・billing / market・Dual-AST・OSC・Wake-on-Join・Ring3 化 x0117〜x0119）は減点せず提案または対象外。ただし**既定経路で走る性質**（Custom の http 展開・既定 tick の Sheet → Arena 写し）は減点対象にした。
- 前回の減点を塞いだだけの修正は、Opus の採点では加点していない（XR キーボード・Dispatcher・kick × active host・despawn・lod / edit E2E・CI ボリューム・trust-boundary 行）。
- 依存監査（ash）は、悪用経路が無いことと、依存更新が guardrails 上「人に回す」対象であることから中間の重み（-1）とした。
- Proprietary（pgvector 閾値・Spot-Check 統計）は OSS ツリーに求めていない。
- 各評価者は相手の文書を読んでいない（Opus は `gpt/` と `evaluation/` 直下のまとめ系を、GPT は `opus/` を参照しない）。まとめは双方の詳細を読み、合意・相違・採用を明示した。
- 基準回帰（ルール B）: 今回の `evaluation.mdc` の変更は第2評価者の名称のみで、採点基準・観点は変えていない。よって B の再判定は該当しない。
- 加点の基準: Opus は、前回の減点を塞いだだけの修正には加点せず、前回提案の実装（outbox 滞留メトリクス、Verifier の改名、client のミュート・ブロック）には加点した。GPT は現行状態を検証済みの設計として採点するため、前回是正の結果（kick の原子化 +3、信頼境界の是正 +2 など）を含む。まとめの採用は両方を併記し、Opus の継続項目は再掲していない。
