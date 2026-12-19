---
id: x0152
slug: client-personal-space-and-voice-ui
status: done
---

# x0152 — パーソナルスペース減衰連動と音声・ミュート Dash UI（未成年セーフティロック）

> **ID:** `x0152` · **slug:** `client-personal-space-and-voice-ui` · **status:** `done` · **area:** `[client, system_ui, auth, docs]` · **surface:** `[desktop, vr]` · **depends_on:** `[x014e, x0151]`

体感 1 文: 誰が話しているかが見え、相手を指して声を止められ、危険を感じたら Dash を開かず退避できる。

根拠: [Protection_of_Minors_in_Calling_Services.md](../Protection_of_Minors_in_Calling_Services.md) Phase 5.1 · §5.4 · [x0148](x0148-client-minor-zoning-ui.md) · [x014e](x014e-client-audio-dsp-safety-core.md) · [x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md)

---

## 保証する / しない（本スライス）

| 保証する | 保証しない |
|:---|:---|
| 現行 Social ルーターには読み取りルートがないため、本スライスに認証済み閲覧者と対象ピアの相互フレンド状態のみを返す有界の一括読み取りを含める。入退室・関係変更時に更新し、未取得・期限切れ・エラーは **fail-closed で非フレンド**扱いとする | 第三者同士の関係一覧の公開、入室 Token 発行への Social 照会の追加、フル Social 管理 UI |
| 非フレンドの `user_root` が閾値（既定 `0.6m`）以内に近づいた際、[x014e](x014e-client-audio-dsp-safety-core.md) の減衰係数を音声ゲインとシーン描画側の対象アバター表現（不透明度／フェード）の双方に適用し、ローカルブロック時はアバター描画も即座に非表示にする | 物理エンジンのコライダー押し返し（当たり判定の変更） |
| Dash（`Room` / `Settings`、Desktop & VR 両対応）にマイク ON/OFF（入室初期値はミュート＝意図しない音声流出防止）、出力音量、参加者別ミュート／ブロック操作と**参加者別音量スライダー**を実装する | 音声波形ビジュアライザ・リップシンク |
| **話者インジケータ**: [x014e](x014e-client-audio-dsp-safety-core.md) の「発話中」フラグ（受信側はフレーム到着＋レベル）から、アバター頭上ネームプレートと Dash 参加者行に発話中アイコンを出す。ミュート・ブロック中の相手にはミュートアイコンを出す（通報対象をユーザーが特定できることが前提条件） | 口形状のリップシンク |
| **自マイク状態の常時表示**: VR では視界内（手首または視野端）に自マイク ON/OFF・送信中を常時表示し、Desktop ではステータスバーに表示する | — |
| **Push-to-Talk / トグル**: キーボード・XR コントローラのボタン割り当てで PTT とトグルを切り替えられる。入出力デバイスの選択とマイクテスト（ローカルループバック）を `Settings` から操作できる | 割り当て UI のフルカスタマイズ（本波は既定割り当て＋PTT/トグル切替のみ） |
| **Safe Mode（パニック操作）**: 1 操作で「非フレンド全員の音声ミュート＋アバター非表示＋自マイク OFF」を適用する。Dash を開かずに使え、解除しても個別ブロック・可聴範囲の設定は維持し、自マイクは OFF のままとする | Safe Mode 中の部屋退出の自動化 |
| **ローカル永続ブロック**: ブロックした `sub` をローカル設定ファイルに保存し、別部屋・再起動後も入室時点から Fast Discard とアバター非表示を適用する（音声データは保存しない） | サーバー側ブロックリストとの同期・端末間共有 |
| `viewer_age_tier == Minor` の場合、「パーソナルスペースシールド ON 固定（解除不可）」「ダイレクト P2P 常時 OFF（Relay 保護固定）」を UI 上でもロック表示する | UI 単体での門番（P2P 遮断 SSoT は world [x014b](x014b-world-voice-p2p-gate.md)、近接強制は DSP [x014e](x014e-client-audio-dsp-safety-core.md)） |
| 公開時の未成年プロフィールは送受信とも相互フレンド限定を既定とし、相互関係の確認前に声を流さない。送信制限は受信側ミュートや表示で代用せず、可聴対象外へ音声を配らない経路ができるまでは未成年の公開音声を有効化しない | クローズドαの部屋共有鍵方式でのフレンド限定送信、相互フレンドの安全性・実年齢 |
| VR ではアバターを指し、参加者行と同じ ID でミュート／ブロック／通報準備へ進める。Desktop / XR 共通の状態で、「ミュート」「ブロック」「端末利用不可」「許可済みだが送信なし」「送信中」を区別する | アバターを見失った際に対象を自動推定すること |

---

## Phase

| Phase | 内容 | 状態 |
|:---|:---|:---|
| 0 | Slice + 目次 | **done** |
| 1 | フレンド判定キャッシュ + 近接シールド描画／音声結合 + Dash 音声／ミュート／minor ロック UI + テスト | **done** |
| 2 | 話者インジケータ + Dash マイク状態拡張 + PTT / デバイス選択 / マイクテスト + 参加者別音量 + 既定ネームプレート + テスト | **done** |
| 3 | Safe Mode + ローカル永続ブロック + テスト | **done** |

### Phase 1 実装メモ（done）

**入れたもの**

- **フレンド判定**: auth-server に `POST /api/v1/social/friends/check`（認証済み・一括 ≤ 64・`{user_ids}` → `{friend_ids}`。`:rate_limited` の共有 `social_mutate` バケットは使わず、認証のみのスコープ）。client は `FriendCache`（TTL 90 s・世代トークン・fail-closed）を `friend_refresh` スレッド（入退室で即時、通常 20 s ごと、失敗は 5 s バックオフ）で更新する。Leave / サインアウトでキャッシュを破棄し、進行中の取得結果も捨てる。
- **近接シールド結合**: `VoiceControl::peer_shield`（friend 状態・閲覧者 tier・距離 → 声ゲイン／アバター不透明度）を、最終ミックスの毎 tick（`RxPipeline::mix_frame` の `shield_gain`）と、リモートアバター描画（`shader.wgsl` の `opacity` ディザ discard）の両方に適用する。ブロック中の相手は描画しない。出力音量は `master_volume` として最終ミックスに掛ける。
- **Dash UI**: Room に **Voice** サブタブ（マイク ON/OFF・出力音量・パーソナルスペース・近くの参加者リストとミュート／ブロック）。上部バーのマイクアイコンは状態に追従し、スピーカーアイコンは Voice を開く。Desktop / XR とも `SharedState::voice` を直接操作し、スナップショットを pull で再描画する。
- **minor ロック**: 閲覧者 tier の既定は Minor（fail-closed）。Minor ではシールド OFF が効かず、ボタンも無効（ロック表示）。あわせて「Direct P2P calls: OFF (relay only)」を固定ラベルで表示する（現行の音声経路は Relay のみ。P2P の遮断 SSoT は x014b の world 門番）。tier は `sync_viewer_age_tier` で JWT 申告から反映する（申告ベース。親文書の方針どおり）。

**意図的な挙動（保証表の補足）**

- 相手の位置が不明（`None`・非有限値）のときは**距離 0＝接触扱い（fail-closed）**で、非フレンドは減衰する。位置を伏せるホストでシールドが無効化されないための選択。相手の同定は `presence_peer_entities`（entity → sub）で行い、Presence 未到達の間は「ブロック相手のアバター非表示」を保証しない（描画対象の同定ができないため）。host generation 切替では entity→sub 表も破棄する（未対応 entity は非フレンド）。同一世代内の entity_id 再利用で Frame が Presence より先に届く短い窓は保証しない。
- **声とアバターの位置の扱いの差**: 声は自分または相手の位置が得られない間、非フレンドを無音にする（`distance_to_entity_m` が `None`）。cell mainline の LOD 帯外で world から prune された相手も同じ扱いで、**可聴範囲は関心領域（AOI）管理に結び付く**（フレンドは聞こえる）。アバター側は表示中の視点（自分の root が無いときは既定視点）からの距離で描く。
- **`friends_among` のコスト**: 入力は ≤ 64 件だが、閲覧者の承認済みフレンドを全件読むためコストはフレンド数に比例する（専用レートバケット未導入と併せて非保証。候補 id に絞った DB 照会は後続）。
- Mute は音声のみ、Block は音声＋アバター非表示。いずれも `sub` 単位（Mute はサインアウトまで RAM；Block のディスク永続は Phase 3）。
- 参加者リストは 6 行まで（960×540 の固定キャンバスに収まる数）（超過分は件数のみ）。表示名は Presence に無いため `sub` 先頭 8 文字。

### Phase 2 実装メモ（done）

**入れたもの**

- **話者インジケータ**: 送信側は VAD `speaking`、受信側はフレーム到着＋ PCM RMS（`audio-core::speaking`）。`VoiceControl` が hangover 付きで公開し、Dash 参加者行に `[talking]` / `[muted]`、公式既定ネームプレート（ワールド空間ビルボード・`sub` 先頭 8 文字）にも反映する。
- **自マイク状態**: voice スレッドが gate / デバイス / speaking から `SelfMicState`（Muted / Ready / Transmitting / Unavailable）を publish。Dash 上部バーのマイクアイコンが追従（送信中＝ unmute ∧ gate Open）。Desktop 常時 HUD は作らない。
- **PTT**: `TalkMode::{Toggle,Hold}`。Desktop `V`（テキスト入力中は無効；Toggle 時は edge `ToggleMic`、Hold 時は press/release）、XR 右 `context`（Hold 時は edge で PTT・ラジアル抑止）。Hold 切替時は mute し直し、既に押下中の context では送信を開始しない。chrome / Room のマイクボタンは Hold 中もラッチ unmute 可能（明示操作；PTT と併存）。フォーカス喪失・ownership 切替・デバイス切替・Leave / RelayLost で Hold 解除＋マイク mute（再開しない）。
- **デバイス選択・マイクテスト**: Settings の Voice 節。UI → `VoiceControl` リクエスト → voice スレッド maintenance が `VoiceIo` を操作。マイクテストは送信経路に載せない（既存 audio-io 契約）。
- **参加者別音量**: `0..=100%`、選択行の `-` / `+`。最終ミックスの `user_volume` に配線。Leave では保持、sign-out で破棄。
- **ネームプレート差し替えフック**: `NameplateProvider` + `DefaultNameplateProvider`。近い順に最大 8。ブロック／shield 完全非表示（opacity 0）はプレートなし；近接の半透明フェード中は talking/mute 可読のためプレートを残す。Inspector / CustomUIX からのユーザー作成は **Feel U2 へ委譲**（本 Phase では公式既定のみ）。

**意図的な非スコープ**

- Desktop 画面へのユーザーコンポーネント HUD・カスタムネームプレート（U2）。
- デバイス／TalkMode／Mute／Safe Mode の永続化（RAM のみ；ブロックのみローカル永続）。
- 「未成年の公開音声は相互フレンド限定」（公開時要件・クローズドαでは送信側を絞れない）。
- ステレオ定位・距離ロールオフ（`SpatialParams` は中央固定のまま）。

### Phase 3 実装メモ（done）

**入れたもの**

- **Safe Mode**: `VoiceControl` の overlay（個別 Mute/Block bits は汚さない）。入ると自マイク OFF・Hold 解除・非フレンドを `peer_audibility` / アバター opacity / ネームプレートで無音・非表示（フレンドは明示 bits のみ）。解除でも mic OFF を強制（Hold / 滞留 unmute を殺す）。Leave では維持（パニック継続）、sign-out で解除。操作: chrome `Hearing`、Room → Voice ボタン、Desktop `F6`（Dash 閉可・合成キー無視）、XR 両手 context 和音（Dash 閉・左押下中は Hold PTT 抑止）。
- **ローカル永続ブロック**: `voice_block_prefs`（アカウント `sub` → peer `sub` 配列。`%APPDATA%/Alchemy/voice_blocks.json` / Unix `~/.config/alchemy/voice_blocks.json`）。Block トグルで当該アカウントへ保存（件数 ≤ 256）。**sign-in**（`sync_viewer_age_tier`）で再適用。sign-out は RAM のみクリア（他アカウントへ漏らさない）。別部屋・再起動後も、同じアカウントで入室した時点から Fast Discard / アバター非表示。

**意図的な非保証**

- サーバー側ブロック同期・端末間共有。
- Safe Mode 中の自動退出。
- Mute / devices / TalkMode / Safe Mode フラグのディスク永続化。

**未実装（後続 / 公開前要件）**

- CustomUIX によるネームプレート／Desktop HUD のユーザー作成。
- 公開時の未成年「相互フレンド限定」送信。

## 完了条件

1. 入室直後は自マイクがミュート状態で始まり、明示操作でのみ送信開始される。
2. 非フレンドが `0.6m`（既定）以内に接近したとき音声ゲインとアバター表示が減衰し、`1.0m` の通常会話距離や相互フレンド相手では減衰しない。
3. `minor` セッションではパーソナルスペースシールドの OFF トグルが無効化され、Desktop↔XR 同期でも解除できない。
4. 参加者リストからのミュート／ブロックを [x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md) の受信と最終ミックスへ適用し、ブロックの場合のみアバターを非表示にする。
5. 発話中の参加者にネームプレートと参加者行の発話中アイコンが表示され、ミュート中の相手にはミュートアイコンが表示される。
6. Safe Mode の 1 操作で各保護が反映され、解除・PTT を押したままのフォーカス喪失・再接続・デバイス切替・Desktop↔XR 切替で送信が勝手に再開しない。輸送／デバイスが利用不可なら「送信中」を表示しない。
7. ブロックした `sub` が再起動後の別部屋でも入室直後から破棄・非表示になる。
8. PTT とトグルの切替、参加者別音量、デバイス選択とマイクテストが Desktop / VR の両方で操作できる。
9. アバターを指す操作と参加者行で同一人物を操作できる。フレンド API が失敗または期限切れになった場合、前のキャッシュで非フレンド相手を引き続き可聴にしない。

## 後続

- [x0154](x0154-client-voice-report-ui-and-wan-e2e.md) 当事者音声通報 UI と WAN E2E

← [目次](../README.md) · [x014e](x014e-client-audio-dsp-safety-core.md) · [x0151](x0151-client-zenoh-voice-bus-and-fast-mute.md) · [親文書](../Protection_of_Minors_in_Calling_Services.md)
