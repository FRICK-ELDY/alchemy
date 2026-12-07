# Alchemy 音声通話・未成年保護・分散連合ゾーニング 実装計画書 (Voice Safety & Zoning Spec)

## 1. 背景と目的（法務・コンプライアンス要件のシステム実装）

Alchemy の音声通話は Zenoh Relay から始め、相互フレンド間のダイレクト P2P は後続波とする。以下はプライバシー・未成年保護のための技術要件であり、日本国内法、米国 COPPA、欧州 DSA、英国 OSA などへの適合をそれ自体で保証しない。法域・運営形態・年齢確認・保存期間の妥当性は公開前に運営側で確認する（[§6.4](#64-公開音声の判定条件)）。

1. **電気通信事業法・出会い系サイト規制法への対応（収益化ステージ分離とゾーニング）**
   - 無料・非営利運営と課金開始は運用上の段階とし、本波でコード分岐は置かない（§5.3）。無料・非営利であることと、必要な手続きの有無は別に確認する。
   - 出会いを主目的とした利用の禁止を利用規約に明記し、`tos_version` で同意を管理する。成人向け交流は `adult_social` に分け、申告に基づく未成年区分を門番で拒否する。
2. **日本の「通信の秘密（電気通信事業法第4条）」の厳守と犯罪抑止の両立**
   - **平常時のサーバー録音・傍受・解析をしない**: Relay は鍵を持たず、正規の空間 host-server は音声を処理しない。クローズドαの共有 Room 鍵は、鍵を持つ改造ホストからの機密性を保証しない。明示的に提出された添付は例外として通報 API が検証し、隔離保存する。
   - **当事者による任意の添付**: クライアントが RAM 上に保持した対象音声を最大60秒、利用者の明示確定時だけ HTTPS で送る。退出やミュートを先に行え、音声なしでも通報できる。
   - **資格発行メタデータの90日保存**: 発行・失効時刻など [x014c](slices/x014c-world-connection-audit-log.md) の項目に限る。実際の入退室や同席の記録ではなく、個々の通報には帰属検証に必要な項目だけを複写する。
3. **グローバル基準の未成年保護（13歳未満排除・未成年P2P完全無効化・空間シールド）**
   - **13歳未満の登録ハードブロック**: `auth-server` の Age Gate で、申告上13歳未満のアカウント作成を拒否する。
   - **第2波の音声は全年齢で Relay 限定**: 正規クライアント同士は音声のために直接接続しない。接続先の Relay や world からの IP 秘匿、Alchemy 外での IP 共有防止は保証しない。
   - **クライアント側の即時自衛**: DSP の出力ピーク制限、近接時の声・アバター減衰、ミュート・ブロック・Safe Mode を備える。音圧や健康上の安全性は保証しない。

---

## 2. 全体アーキテクチャとデータフロー

```mermaid
flowchart TB
    classDef auth fill:#4e2a8e,stroke:#d0bfff,stroke-width:2px,color:#fff
    classDef greenZone fill:#1b4332,stroke:#74c69d,stroke-width:2px,color:#fff
    classDef yellowZone fill:#b7410e,stroke:#ffd8a8,stroke-width:2px,color:#fff
    classDef redZone fill:#800f2f,stroke:#ff8fa3,stroke-width:2px,color:#fff
    classDef clientMinor fill:#0077b6,stroke:#90e0ef,stroke-width:2px,color:#fff
    classDef clientAdult fill:#2d6a4f,stroke:#b7e4c7,stroke-width:2px,color:#fff
    classDef zenoh fill:#005f73,stroke:#94d2bd,stroke-width:2px,color:#fff

    subgraph AuthLayer["🔑 1. auth-server (Age Gate & ToS SSoT)"]
        AgeCheck["生年月日検証 & ToS同意 (tos_version)<br/>・13歳未満: 登録拒否 (403)<br/>・13〜17歳: age_tier = minor<br/>・18歳以上: age_tier = adult"]:::auth
        JWT["RS256 JWT 発行<br/>claims: sub, age_tier, tos_version（p2p_allowed は載せない · x0145）"]:::auth
        AgeCheck --> JWT
    end

    subgraph WorldLayer["🏰 2. world-server (3段階ゾーニング & 監査ログ & 連合フィルタ)"]
        Gate["AccessGate & Allocation 発行<br/>・JWTの age_tier と部屋の content_rating を照合<br/>・接続メタデータ監査ログ記録 (90日TTL)<br/>・短命mTLS証明書 + Room鍵AEAD + allow_p2p 判定"]:::auth
        Z1["🟢 all_ages (全年齢: 13+)"]:::greenZone
        Z2["🟡 adult_social (成人交流・RP・マッチング集会: 18+)"]:::yellowZone
        Z3["🔴 nsfw (R-18表現: 18+ & オプトイン)"]:::redZone
        Gate --> Z1 & Z2 & Z3
    end

    subgraph NetworkLayer["⚡ 3. 音声通話ルーティング (relay-server / P2P)"]
        Relay["🛡️ relay-server (zenohd)<br/>・暗号化されたOpusを保存せず中継<br/>・第2波は全年齢でRelay限定"]:::zenoh
        P2P["🤝 ダイレクト P2P（後続波）<br/>・双方 adult かつ相互フレンドで明示許可時のみ"]:::clientAdult
    end

    subgraph ClientLayer["🥽 4. alchemy-client (Pure Rust Audio DSP & 当事者通報)"]
        C_Minor["👦 未成年クライアント (minor)<br/>・adult_social / nsfw をUI非表示<br/>・P2P機能ロック (常時Relay)<br/>・非フレンド近接シールド標準ON"]:::clientMinor
        C_Adult["🧑 成人クライアント (adult)<br/>・DSP出力ピーク制限<br/>・RAM上に最大60秒の音声を一時保持<br/>・🚨 明示確定時のみ選択した音声を運営へ送信"]:::clientAdult
    end

    JWT -.-> C_Minor & C_Adult
    C_Minor ===>|"all_ages のみ入室可"| Gate
    C_Adult ===>|"レーティング・入室条件を照合"| Gate
    Gate ===>|"allow_p2p = false 強制"| Relay
    Gate -.->|"後続波のみ"| P2P
```

---

## 3. コンポーネント別実装仕様

### Phase 1: `alchemy-protocol`（Protobuf ワイヤ契約の拡張）

対象リポジトリ: `protocol` (`alchemy-protocol`)

1. **ゾーニング区分（`ContentRating`）と年齢区分（`AgeTier`）の定義**
   - 既存の Room / World 関連 `.proto` および Audio / Report 関連 `.proto` に以下の列挙型とフィールドを追加する（既存フィールド番号は壊さないこと）。

```protobuf
// コンテンツ・部屋の3段階ゾーニング区分
enum ContentRating {
  CONTENT_RATING_UNSPECIFIED = 0;
  CONTENT_RATING_ALL_AGES = 1;      // 🟢 全年齢 (13歳以上)
  CONTENT_RATING_ADULT_SOCIAL = 2;  // 🟡 18+ 成人交流・飲酒・結婚相談RP等 (性的表現なし・未成年遮断)
  CONTENT_RATING_NSFW = 3;          // 🔴 18+ R-18 成人向け表現 (オプトイン必須)
}

// ユーザーの年齢区分 (生年月日自体はワイヤに流さず区分のみ伝達)
enum AgeTier {
  AGE_TIER_UNSPECIFIED = 0;
  AGE_TIER_MINOR = 1;  // 13〜17歳 (P2P強制無効・all_agesのみ)
  AGE_TIER_ADULT = 2;  // 18歳以上
}
```

2. **音声ストリームパケット（`AudioFrame`）の定義**
   - Zenoh の現行 `wire_cap` キー体系（`alchemy/dev/room/{room_id}/{wire_cap}/audio/{sender_id}`）上で流す音声ペイロードを定義する。
   - [x0149](slices/x0149-audio-wire-contract.md) の Ed25519 署名を必須とし、部屋・発言者・セッション鍵・epoch は再構成して検証する。共有鍵の AEAD だけでは発言者を認証できない。

---

### Phase 2: `auth-server`（Age Gate・未成年判定・利用規約バージョンの強制）

対象リポジトリ: `auth-server` (Elixir / Phoenix / Ash)

1. **ユーザー登録・更新時の Age Gate（13歳未満排除と `age_tier` 算出）**
   - `User` リソースに `birth_date`（または登録時年齢確認結果）を保持し、登録アクションで以下を検証する：
     - **13歳未満**: アカウント作成を拒否（申告ベース）。
     - **13歳以上〜18歳未満**: `age_tier = :minor` として判定。
     - **18歳以上**: `age_tier = :adult` として判定。
   - ※生年月日（`birth_date`）そのものは個人情報保護のため外部公開や JWT への直接埋め込みを行わず、計算された `age_tier`（`"minor"` | `"adult"`）のみを JWT クレームに含める（§5.2 候補1・`p2p_allowed` は JWT に載せず `world-server` Allocation / Token 応答の `allow_p2p` で判定）。

2. **利用規約（`tos_version`）の同意チェック強化**
   - auth は同意済み版を JWT に載せ、world は要求版と不一致なら入室資格を発行しない。再同意は画面に提示した版に束縛する（[x014a](slices/x014a-auth-tos-version-gate.md)）。

---

### Phase 3: `world-server`（3段階ゾーニング・P2P遮断・90日接続監査ログ・当事者通報API）

対象リポジトリ: `world-server` (Elixir Umbrella)

1. **3段階ゾーニングと連合カタログフィルタリング**
   - Room / Session スキーマに `content_rating`（`:all_ages` | `:adult_social` | `:nsfw`、デフォルト `:all_ages`）を追加する。
   - **一覧取得 API（Catalog Filter）**:
     - リクエスト元の JWT が `age_tier == "minor"` の場合、サーバー側クエリで `:adult_social` および `:nsfw` の部屋を **100% 除外** して返却する。
     - 外部の連合サーバー（Federation Node）から S2S 同期された部屋リストについても、連合ポリシー（`FederationPolicy.max_allowed_rating`）およびユーザーの `age_tier` でフィルタリングする。
   - **入室ゲート（Hard AccessGate）**:
     - `alchemy://` ディープリンクや API 直叩きで入室要求（Allocation / Room Token 発行）が来た際、`age_tier == "minor"` のユーザーが `:adult_social` または `:nsfw` の部屋へ入ろうとした場合は **必ず `403 Forbidden` で物理遮断** する。
   - **部屋の途中昇格（Rating Promotion）**:
     - [x0147](slices/x0147-world-rating-promote-evict.md) は鍵回転と次回発行時の拒否であり、既発行資格の即時失効ではない。端末が世代変更を検知した後は音声を停止・切替する。初回の公開音声はレーティング固定のインスタンスで始め、成人向けへ移る場合は別ルームに再入室する（§6.4）。

2. **未成年保護のためのダイレクトP2P強制無効化**
   - 第2波は全員に `allow_p2p: false` を返し、障害時も Relay 以外へ切り替えない。年齢・フレンド関係による経路の許可判定は P2P 実装波で扱う（[x014b](slices/x014b-world-voice-p2p-gate.md)）。

3. **「通信の秘密」に配慮した接続メタデータ監査ログ（90日自動削除）**
   - **絶対禁止事項**: 通話音声データやテキストチャット本文を常時ログ記録してはならない。
   - **実装する監査ログ（`ConnectionAuditLog`）**:
     - Room Token 発行時に鍵世代を含む [x014c](slices/x014c-world-connection-audit-log.md) の項目を記録し、GenServer の定期パージで作成から90日を経過した通常の記録を削除する。

4. **当事者録音クリップ添付の通報受付 API（`POST /api/v1/moderation/voice_reports`）**
   - 被害者クライアントが「🚨 通報ボタン」を押した際のみ呼び出されるエンドポイントを作成する。
   - 受信データ：
     - `reporter_user_id`（JWT から取得）
     - `reported_user_id`
     - `room_id`
     - `reason_category`（`:grooming_minor`, `:extortion_crime`, `:harassment`, `:nsfw_in_all_ages` 等）
     - 任意の `VoiceReportClip`（署名付き Opus、最大60秒）。[x0153](slices/x0153-world-voice-report-api.md) に従い、運営側で検証して R2 の非公開隔離バケットに保存する。DB はオブジェクトキー・ハッシュ等のメタデータのみ。

---

### Phase 4: `relay-server` (`zenohd`) の音声ルーティングと ACL 整合

対象リポジトリ / ディレクトリ: `relay-server/config.wan.json5`

1. **現行 `wire_cap` キー体系での音声トピック ACL 確認**
   - 既存の `x004e` / `x0069` で確立した `alchemy/dev/room/{room_id}/{wire_cap}/...` 構造を維持する。
   - `CN=alchemy-guest` および `CN=alchemy-host` が音声サフィックス（例：`.../audio/*`）に対して `put` (ingress) および `declare_subscriber` (ingress) / `put` (egress) を行えるよう、`config.wan.json5` の ACL ルールを確認・調整する。
   - **非保存の徹底**: `zenohd` 側では音声トピックに対する Storage プラグインやファイル書き出しを一切有効にしない（純粋なオンメモリ通過のみ）。

---

### Phase 5: `alchemy-client`（Pure Rust 音声パイプライン・ローカル自衛・60秒リングバッファ）

対象リポジトリ: `client` (`alchemy-client`)

1. **Pure Rust DSP とローカル自衛**
   - `#![forbid(unsafe_code)]` 方針を維持し、`client/audio` の再生パイプラインに以下を組み込む：
     - **ハードリミッター**: 音量調整後の最終ミックスでデジタル出力ピークを制限する（既定 `-1.0 dBFS`）。実機の音圧は保証しない。
     - **パーソナルスペース減衰（非フレンド急接近シールド）**: 相手が非フレンドの場合、アバター間距離が閾値（既定 `0.6m`。通常の VR 会話距離約 1m は減衰しない · §6）以内に近づいた際に音声ゲインとアバター不透明度を自動で減衰させる（未成年 `minor` モードではデフォルト強制 ON）。
     - **ローカルミュート／ブロック**: 受信層と最終ミックスで止め、アプリ内に待機中の音声も無効化する。ブロックはアバター表示も止める。OS に引き渡し済みのサンプルは取り消せない。

2. **オンメモリ60秒リングバッファ（Voice Clip Ring Buffer）の実装**
   - **平常時の動作**:
     - 再生対象に採用された署名付き Opus と本人の送信音声を、サイズ上限および最大60秒の保持窓付きの RAM リングに置く。アプリはディスクに書かず、OS のスワップ・ダンプや物理消去は保証しない。
   - **通報時の動作（ユーザー明示操作時のみ送信）**:
     - 音声なしでも送信できる。明示下書きがある場合のみ退出後も対象分を RAM に最大5分残し、利用者の確定時にだけ HTTPS 送信する。自分の音声は別の明示選択で添付する（[x014f](slices/x014f-client-voice-ring-buffer.md)・[x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md)）。

---

## 4. 実装ステップと Cursor エージェントへのガードレール

### 守るべきガードレール（既存実装との整合性）
1. **Zenoh キー式と Ephemeral mTLS の維持**:
   - 現行の `alchemy/dev/room/{room_id}/{wire_cap}/...` キー体系（`x004e`）および Room 鍵 AEAD（`x0069`）を壊さず、その上に音声パケットとゾーニング判定を統合すること。
2. **新規クレート・依存追加の最小化**:
   - Elixir 側・Rust 側ともに、既存の依存クレートで実装可能な部分（リングバッファ、ACL、Ash リソース拡張、DSP リミッター計算等）は新規依存を追加せずに実装すること。もし Opus エンコード/デコード等で新規クレートが必要な場合は、実装前に人間に承認を求めること。

### 推奨する実装順序
- **Step 1（ゾーニング完了・音声発行済）**: `alchemy-protocol` に `ContentRating`, `AgeTier` → [x0144](slices/x0144-zoning-wire-enums.md)（done）；`AudioFrame`・`PresenceAssignment.session_pub`・Ed25519 署名・音声キー式 → [x0149](slices/x0149-audio-wire-contract.md)。
- **Step 2（ゾーニング完了・規約発行済）**: `auth-server` に13歳未満ブロック・`age_tier` JWT → [x0145](slices/x0145-auth-age-tier-jwt.md)（done）；`tos_version` 強制・再同意ゲート → [x014a](slices/x014a-auth-tos-version-gate.md)。
- **Step 3a（ゾーニング完了）**: `world-server` に3段階ゾーニング（一覧フィルタ・入室ハードゲート）→ [x0146](slices/x0146-world-content-rating-gate.md)（done）、途中昇格時の鍵回転と再発行拒否 → [x0147](slices/x0147-world-rating-promote-evict.md)（done）。
- **Step 3b（音声・監査・通報発行済）**: P2P 許可判定（`allow_p2p: false` 門番）→ [x014b](slices/x014b-world-voice-p2p-gate.md)、90日接続監査ログ＋自動パージ → [x014c](slices/x014c-world-connection-audit-log.md)、`zenohd` 音声 ACL＋Presence `session_pub` → [x014d](slices/x014d-relay-audio-acl-and-presence-spk.md)、当事者録音通報受付 API＋帰属検証 → [x0153](slices/x0153-world-voice-report-api.md)。
- **Step 4a（ゾーニング完了）**: `alchemy-client` に未成年 UI フィルタ → [x0148](slices/x0148-client-minor-zoning-ui.md)（done）。
- **Step 4b（音声・DSP・通報発行済）**: Pure Rust DSP セーフティコア → [x014e](slices/x014e-client-audio-dsp-safety-core.md)、60秒オンメモリリングバッファ → [x014f](slices/x014f-client-voice-ring-buffer.md)、音声 I/O＋Opus 境界（依存承認済み）→ [x0150](slices/x0150-client-audio-io-opus-backend.md)、Zenoh 音声送受信＋受信・再生時ミュート → [x0151](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md)、近接シールド描画連動＋音声 UI → [x0152](slices/x0152-client-personal-space-and-voice-ui.md)、通報 UI＋WAN E2E → [x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md)。

---

## 4.1 ゾーニングスライス（完了）

第1波は **AgeTier / ContentRating / 門番 / minor UI**。

| ID | slug | 状態 | 要約 |
|:---|:---|:---|:---|
| [x0144](slices/x0144-zoning-wire-enums.md) | `zoning-wire-enums` | done | protocol に `AgeTier` / `ContentRating`（音声スキーマなし） |
| [x0145](slices/x0145-auth-age-tier-jwt.md) | `auth-age-tier-jwt` | done | 13歳未満拒否・JWT `age_tier`（`p2p_allowed` なし） |
| [x0146](slices/x0146-world-content-rating-gate.md) | `world-content-rating-gate` | done | Room `content_rating`・カタログ除外・入室 Hard AccessGate |
| [x0147](slices/x0147-world-rating-promote-evict.md) | `world-rating-promote-evict` | done | 昇格時 `room_key` epoch 回転 → 再発行で minor 拒否 |
| [x0148](slices/x0148-client-minor-zoning-ui.md) | `client-minor-zoning-ui` | done | minor UI 非表示・adult レーティング選択（最小） |

依存: `x0144` → `x0145` → `x0146` → `x0147`；`x0148` は `x0145`+`x0146`。

## 4.2 音声通話・セーフティ・監査・通報スライス（発行済）

第2波は **Zenoh Relay 音声通話・Ed25519 署名・ローカル自衛・90日資格発行ログ・任意の音声付き通報**。この12本の完了は信頼できるホストでのクローズドαの目安であり、公開可否は [§6.4](#64-公開音声の判定条件) で別に判定する。P2P と連合リモートカタログは後続波。

| ID | slug | 状態 | 要約 |
|:---|:---|:---|:---|
| [x0149](slices/x0149-audio-wire-contract.md) | `audio-wire-contract` | done | `AudioFrame`（再構成可能フィールドはワイヤ非搭載）/ `AudioCheckpoint` / `VoiceReportClip`・`PresenceAssignment.session_pub`・`AeadKind::Audio`・Ed25519 署名・音声キー式 |
| [x014a](slices/x014a-auth-tos-version-gate.md) | `auth-tos-version-gate` | done | JWT `tos_version`・再同意 API・world `required_tos_version` 入室ゲート・client 再同意導線 |
| [x014b](slices/x014b-world-voice-p2p-gate.md) | `world-voice-p2p-gate` | done | `World.VoiceRouting` 定数 `false`（本判定述語は P2P 実装波）＋ `/tokens` `allow_p2p: false` 刻印 |
| [x014c](slices/x014c-world-connection-audit-log.md) | `world-connection-audit-log` | done | `ConnectionAuditLog`（IP / mTLS fingerprint / `session_pub_spk`）＋ 90日定期パージ GenServer |
| [x014d](slices/x014d-relay-audio-acl-and-presence-spk.md) | `relay-audio-acl-and-presence-spk` | done | `zenohd` `…/audio/*` ACL（非保存中継）＋ host/client `PresenceAssignment.session_pub` 配信 |
| [x014e](slices/x014e-client-audio-dsp-safety-core.md) | `client-audio-dsp-safety-core` | done | Pure Rust DSP（ジッターバッファ＋隠蔽フック・VAD/DTX・距離減衰・非フレンド `0.6m` 近接減衰・`-1.0 dBFS` リミッター） |
| [x014f](slices/x014f-client-voice-ring-buffer.md) | `client-voice-ring-buffer` | done | アプリ内 RAM の最大60秒リング・明示した通報下書き |
| [x0150](slices/x0150-client-audio-io-opus-backend.md) | `client-audio-io-opus-backend` | done | 【依存承認済み 2026-12-06: `cpal` / `opus`（libopus FFI）】OS 音声 I/O ＋ 48kHz 20ms Opus 境界（`NullAudioBackend` 付） |
| [x0151](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md) | `client-zenoh-voice-bus-and-fast-mute` | done | Zenoh 音声 Pub/Sub・署名と世代検証・受信と最終ミックスでのミュート |
| [x0152](slices/x0152-client-personal-space-and-voice-ui.md) | `client-personal-space-and-voice-ui` | planned（Phase 1 done） | フレンド判定連動の近接シールド（声＋アバター減衰）・話者インジケータ・PTT・参加者別音量・Safe Mode・ローカル永続ブロック・minor ロック Dash UI |
| [x0153](slices/x0153-world-voice-report-api.md) | `world-voice-report-api` | done | 隔離ストレージ `ClipStore` ＋ OTP Ed25519 / 監査台帳帰属検証付き `POST /api/v1/moderation/voice_reports` |
| [x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md) | `client-voice-report-ui-and-wan-e2e` | active（Phase 1 done · Phase 2 planned） | 音声なし・明示添付の通報 UI（Phase 1 done）、WAN E2E と実機計測（Phase 2 planned） |

依存:
- ワイヤ・中継: `x0144` → `x0149` → `x014d`
- 認証・世界・通報: `x0145` → `x014a`；`x0146` → `x014b`, `x014c`；`x0149` + `x014c` → `x0153`
- クライアント音声・E2E: `x014e` → `x0150`；`x0149` → `x014f`；`x014b` + `x014d` + `x014e` + `x014f` + `x0150` → `x0151` → `x0152`；`x014a` + `x014f` + `x0152` + `x0153` → `x0154`

---

## 5. 第2波スライスの設計判断

以下は第2波の基本方針。公開に必要な別スライスは [§6.4](#64-公開音声の判定条件) を参照。

### 5.1 通報クリップの改ざん防止（送信者帰属） — **音声波で確定（候補1）**

| 問い | 現状のギャップ |
|:---|:---|
| 誰が「この音声は当該ユーザーが送った」と検証できるか？ | Room 鍵 AEAD（`x0069`）は参加者**共有鍵**。部屋の外からの改ざんは防げるが、**同室の参加者なら他人の `sender_user_id` を名乗るフレームを作れる** |

- **採用**: **候補 1（Ed25519 セッション署名による暗号学的送信者帰属）**。
  - `AudioFrame` は [x0149](slices/x0149-audio-wire-contract.md) のカノニカルバイト列へ署名する。部屋・発言者・公開鍵・epoch は再構成し、署名 `sig` はフレームに載せる。受信側で署名に加え、重複・再生期限・ミュートを検証する。
  - **ライブ受信検証（クローズドα）**: host が検証済み Room Token の `cnf.spk` を `PresenceAssignment.session_pub` に載せ、クライアントが受信時に使う。host の鍵割当を信頼する構成であり、公開時はこの信頼を外す（[x014d](slices/x014d-relay-audio-acl-and-presence-spk.md)・§6.4）。
  - **運営通報検証（host 非信頼）**: `world-server` 自身の資格発行記録と署名で照合する。認証した鍵による署名と、発行記録との整合までが保証範囲で、同席・聴取・実際の発話時刻や会話全体の完全性は証明しない（[x0153](slices/x0153-world-voice-report-api.md)）。

### 5.2 JWT クレームは `age_tier` のみにするか — **ゾーニング波で確定（候補1）**

| 問い | 論点 |
|:---|:---|
| `p2p_allowed` を JWT に載せるか？ | `p2p_allowed` は `age_tier` から導けるうえ、**相互フレンド・相手の年齢・ユーザー設定**は通話相手が決まるまで確定しない。JWT に載せると「クレーム＝最終許可」と誤読されやすい |

- **採用**: 候補 1。JWT には `age_tier`（および `tos_version` 等）のみ。[x0145](slices/x0145-auth-age-tier-jwt.md) が刻み、[x014b](slices/x014b-world-voice-p2p-gate.md) が world `/tokens` 応答に `allow_p2p: false` を刻印する。
- **保証したいこと**: auth は年齢区分の SSoT、world が入室・Allocation 時に経路（relay 固定 / 将来の P2P）を最終判定すること。

### 5.3 Stage 1 / Stage 2（収益化ステージ）で何が切り替わるか — **音声波で確定**

| 問い | 論点 |
|:---|:---|
| 環境変数・設定で切り替える「ステージ」の具体物は何か？ | §1 に Stage 1（完全無料・非営利）と Stage 2（課金＝電気通信事業届出済み）とあるが、コンポーネント別仕様に**どの API・ログ・UI・機能が変わるか**が未記載 |

- **採用**: 本波では環境変数による**コード機能分岐は置かず**、`REQUIRED_TOS_VERSION` 強制（[x014a](slices/x014a-auth-tos-version-gate.md)）と 90日接続監査ログ（[x014c](slices/x014c-world-connection-audit-log.md)）を標準装備した上で、Stage 切替は利用規約バージョン更新と運用手順で管理する。課金ゲートは将来の `market-server`（BSL-1.1）導入時に定義する。

### 5.4 年齢区分は自己申告であることの保証表への明記 — **ゾーニング波で確定**

| 問い | 論点 |
|:---|:---|
| `age_tier` は何を保証するか？ | `birthday` は登録時入力。政府 ID 連携や親の同意フローは本計画に含まれない |

- **保証する**: 申告された生年月日から算出した区分に基づき、登録拒否（13歳未満）・カタログ除外・入室拒否・P2P 無効化・近接シールド強制を**一貫して適用**すること。
- **保証しない**: 申告の真実性、なりすまし防止、保護者同意、公的年齢証明。
- **採用**: [x0145](slices/x0145-auth-age-tier-jwt.md) / [x0146](slices/x0146-world-content-rating-gate.md) / [x0148](slices/x0148-client-minor-zoning-ui.md) / [x014b](slices/x014b-world-voice-p2p-gate.md) / [x0152](slices/x0152-client-personal-space-and-voice-ui.md) の保証表に「申告ベースの `age_tier`」を明記する。

### 5.5 通報クリップの保存先（世界境界） — **音声波で確定（候補1）**

| 問い | 論点 |
|:---|:---|
| 暗号化クリップのオブジェクト置き場はどこか？ | `world-server` に R2 保存経路は現状なし。`assets-server` 経由か、world 専用隔離バケットかでライセンス・検疫境界が変わる |

- **採用**: **候補 1（`world-server` がモデレーション専用隔離バケットへ直接保存）**。[x0153](slices/x0153-world-voice-report-api.md) で `World.Moderation.ClipStore` Behaviour を設け、dev/test はローカル隔離ディレクトリ、prod は既存の `:req` + `:crypto` SigV4 で R2 専用隔離バケットへ直接 PUT する（新規 Hex 依存なし・公開 `assets-server` CAS と完全分離）。

### 5.6 90日パージの実装手段 — **音声波で確定**

| 問い | 論点 |
|:---|:---|
| Oban を導入するか？ | 計画書は Oban を例示しているが、world の依存に Oban は無い。`RoomKeyRotator` 相当の GenServer 定期削除なら新規依存なし |

- **採用**: **`RoomKeyRotator` 同型の GenServer 定期パージ**（`World.Audit.ConnectionLogPurger` · [x014c](slices/x014c-world-connection-audit-log.md)）。Oban 等の新規 Hex 依存は追加しない。

### 5.7 通報クリップの保持期間 — **音声波で確定**

| 問い | 論点 |
|:---|:---|
| 証拠クリップと通報メタデータをいつまで保持するか？ | 音声は個人データであり無期限保持は避けたいが、審査・開示請求への対応期間は確保したい |

- **採用**: 設定 `:world, :voice_report_retention_days` の**既定 180日**。経過後、または案件クローズ後に `ClipStore` と DB から削除する（[x0153](slices/x0153-world-voice-report-api.md)）。運用上の必要が生じた場合は設定値で変更する。

---

## 6. VR 音声体験レビュー反映（第2波スライスへの追記と後続波の論点）

安全・法務設計に加え、「音声通話として普通に快適か」の観点で第2波を見直した結果。

### 6.1 第2波スライスへ反映済みの修正

| 論点 | 反映先 | 内容 |
|:---|:---|:---|
| ミュートのすり抜け | [x0149](slices/x0149-audio-wire-contract.md) · [x0151](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md) · [x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md) | `zenohd` ACL は CN 単位で任意 guest が任意 `…/audio/{sub}` へ put できる。署名検証はキー式セグメントの `sub` に対応する鍵で行い、検証後に再度ミュート照合する |
| ライブ送信者帰属の host 信頼 | [x014d](slices/x014d-relay-audio-acl-and-presence-spk.md) | `PresenceAssignment.session_pub` は host（ユーザー運用）が配るため、ライブ上のなりすましは悪意ある host なら可能。非保証に明記（通報検証は host 非信頼のまま） |
| 提出音声の完全性の範囲 | [x0149](slices/x0149-audio-wire-contract.md) · [x014f](slices/x014f-client-voice-ring-buffer.md) · [x0153](slices/x0153-world-voice-report-api.md) | `AudioCheckpoint` で全数の揃う区間だけ照合。欠落がある区間・チェックポイントなしは照合不能と表示する。自分の発言は任意添付。保持窓は単調時刻、鍵・epoch ごとに区分 |
| 証拠の保持と閲覧統制 | [x014c](slices/x014c-world-connection-audit-log.md) · [x0153](slices/x0153-world-voice-report-api.md) | クリップ保持期間（既定 180日・設定で変更可能）、閲覧ごとのアクセス監査、発行記録から帰属に必要な項目のみを案件に複写 |
| ワイヤ肥大と CPU | [x0149](slices/x0149-audio-wire-contract.md) · [x014e](slices/x014e-client-audio-dsp-safety-core.md) · [x0150](slices/x0150-client-audio-io-opus-backend.md) · [x0151](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md) | `room_id` / `sender_sub` / `session_pub` は署名対象だがワイヤ非搭載。VAD + DTX 必須。音声経路は再利用バッファで毎フレーム確保なし |
| 音質の基本 | [x014e](slices/x014e-client-audio-dsp-safety-core.md) · [x0150](slices/x0150-client-audio-io-opus-backend.md) | ノイズゲート・簡易 AGC、Opus PLC / FEC による欠落補間、デバイス選択・マイクテスト |
| 会話を壊す近接減衰 | [x014e](slices/x014e-client-audio-dsp-safety-core.md) · [x0152](slices/x0152-client-personal-space-and-voice-ui.md) | 閾値 `1.2m` → 既定 `0.6m`。通常の VR 会話距離（約 1m）は減衰しない |
| VR 音声 UX の欠落 | [x0152](slices/x0152-client-personal-space-and-voice-ui.md) | 話者インジケータ（通報対象の特定に必須）、自マイク状態の常時表示、PTT、参加者別音量、Safe Mode、ローカル永続ブロック |
| 過剰実装 | [x014b](slices/x014b-world-voice-p2p-gate.md) | P2P が存在しない本波では `allow_p2p` を定数 `false` とし、`/tokens` にフレンド照会（S2S）を足さない |

### 6.2 数値目標（第2波で計測・記録）

| 指標 | 目標 | 計測 |
|:---|:---|:---|
| 口から耳までの遅延 p95（同一リージョン・ロスなし） | `≤ 200ms` | [x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md) Desktop・実 HMD での実測。Compose の送信→ミキサー投入は別指標 |
| ローカル処理遅延（デバイスバッファ＋エンコード＋デコード） | `≤ 60ms` | [x0150](slices/x0150-client-audio-io-opus-backend.md) |
| 負荷シナリオ | 30人・同時発話5人。通常・ロス／混雑下の p50 / p95、途切れ、受信帯域、署名検証 CPU、空間同期への影響を記録 | [x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md) |
| ミュート操作→音停止 | 次のアプリ内ミックスから対象を除外。実機の OS バッファ分を含めた停止時間も記録 | [x0151](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md)・[x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md) |

計測結果: （未計測）

### 6.3 後続波の論点（第2波では非保証）

| 論点 | 理由 |
|:---|:---|
| **音声トランスポートの検証（QUIC / best-effort 経路）** | 現行 WAN は `tls/`（TCP）のみで、ロス時のヘッドオブラインブロッキングが音声遅延を直撃する。Zenoh の現行バージョンで使える経路を検証するスライスを第2波と並行で立てる |
| 部屋モデレーターによる全体ミュート | ローカル自衛やキックとは別の権限。発言を止めても聴取資格を残せるよう、送信資格の失効・反映を設計する。部屋鍵回転だけを全体ミュートとはしない |
| 音声ゾーン・拡声（ステージ） | イベント用途の VR では必須級 |
| 距離による配信カリング | 全員が部屋内全話者を受信する。大人数部屋で帯域と検証 CPU が人数に比例して増える |
| HRTF・エコーキャンセル（AEC） | パンニングのみでは前後定位が弱い。スピーカー利用のデスクトップでエコーが出る（いずれも新規依存の人間承認が必要になる見込み） |
| 招待制 `all_ages` 部屋での成人と未成年の 1 対 1 | IP の露出を避ける設計だけでは、閉じた部屋での接触リスクは減らない。第2波は接触自体を制限しない |

### 6.4 公開音声の判定条件

**着手順**: 信頼できる参加者・ホストのもとで Desktop と実 HMD を使う Relay 通話を早期に通し、遅延・音切れ・発言者表示・マイク停止を確かめる。第2波の完了や Compose の緑は公開可の判定ではない。以下の未充足項目は公開前の後続スライスまたはリリース作業として扱う。

1. **空間ホストから音声の信頼を分離**: world が署名した `(sub, room_id, voice_epoch, session_pub, 有効期間)` をクライアントが独立に検証する。Presence は位置の対応付けに使い、発言者認証の正本にしない。音声鍵は空間鍵と分離し、空間ホスト資格だけでは発行しない。ホスト運用者が正規の会話参加者として聴く権限は別に扱う。空間ホストが不正な鍵対応を提示しても発言者として受理せず、空間ホスト資格だけでは復号できないことを確認する。
2. **切替後の新発話を旧参加者へ送らない**: 公開初版は音声有効なルームのレーティングをサーバー側で固定し、成人向けに移るなら別 ID・別鍵の部屋へ入室する。キック時は、world が定める切替境界で旧世代を停止するか通話全体を一旦終了し、再認可された参加者・新鍵でのみ再開する。Room Token 再発行の拒否や15秒プローブへの依存を即時遮断と数えない。検知が遅れた端末・旧資格を保持する端末・待機音も含めて検証する。
3. **未成年の公開音声は相互フレンド限定を既定**: 受信ミュートだけでは、未成年のマイクが非フレンドに届くことを防げない。可聴対象外へ配信されないことを送信側も含めて検証し、保証できるまで未成年プロフィールへの公開音声は有効化しない。招待制の成人・未成年の1対1は別途扱いを決める。Relay 経由でも接触そのものは防がない。
4. **実測と運用で公開範囲を決める**: 実 HMD / Desktop と実 WAN で §6.2 を測り、遅延・途切れ・空間同期への影響から公開人数を決める。規約の提示・再同意、音声なし通報・退出後の下書き、審査責任者と閲覧権限、保持・削除、法域ごとの運用を確認してから公開する。