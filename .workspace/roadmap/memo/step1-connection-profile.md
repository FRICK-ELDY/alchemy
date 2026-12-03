# Alchemy メモ — Step1 接続先選択（FRICK public / 新しい接続先）

* **種別**: `memo/` 作業メモ。正本ではない
* **日付**: 2026-12-04
* **関連**: [`client/app/src/operator_prefs.rs`](../../../client/app/src/operator_prefs.rs) · [`client/app/src/system_ui/dash/worlds.rs`](../../../client/app/src/system_ui/dash/worlds.rs)（Step1 カード文言）· [`slices/x007c-worlds-catalog-join-host.md`](../slices/x007c-worlds-catalog-join-host.md)（Step1 OperatorKind と Server Operator の区別）· [`code_artifact.md`](../code_artifact.md) / [`TRADEMARKS.md`](../../../TRADEMARKS.md)（Alchemy 商標と運営者名の分離）
* **スライス**: [x0126](../slices/x0126-step1-frick-public-list.md)（A）· [x0127](../slices/x0127-connection-endpoints-advanced.md)（C）· [x0128](../slices/x0128-connection-recent-profiles.md)（B）· [x0129](../slices/x0129-settings-connection-profile.md)（D）。段 E は未採番
* **目的**: 分散連合と矛盾しない入り口文言・レイアウト・Custom 4 エンドポイント方針を固定し、後続スライスの前提にする

---

## 1. 判断

* **入り口の主役は「Official カード」ではなく「迷わず入れる 1 本の接続」**
* 画面上の「Official / 公式」は使わない。プロトコル特権ノードではない
* 既定入口の表示名は **`FRICK public`**（読みやすさ優先。バッジなし）
* 住所行は実体どおり **`frick-eldy.com`**
* Custom はカテゴリカードではなく **「新しい接続先を作る」**
* Custom は **かんたん 1 行 + Advanced で auth / world / assets / relay の 4 本**
* **HTTPS 同一オリジン展開でも relay だけ別ホストを許す**（正規の上級オプション）

内部の `OperatorKind::Official` / `Custom` はエンドポイント束の種別として残してよい。**画面ラベルと OperatorKind 識別子は一致させなくてよい**。

---

## 2. なぜこうするか

| 現状の問題 | 置き換え |
|:---|:---|
| `OFFICIAL SERVER` が「本物／他は二流」に聞こえる | 運営者名 `FRICK public`＝プリセット入口。Alchemy＝プロトコル／クライアント |
| 3 カード（Official / Federation / Custom）が思想選択を強いる | 接続先リスト + Direct connect。「どこに繋ぐか」が第一質問 |
| Federation が Coming soon なのに真ん中カード | フッター／後段の Browse に退避 |
| Custom が host 1 本のみ（`expand_custom`） | 大半は 1 行展開のまま。分離デプロイは Advanced 4 欄 |

連合で守る身分は主に **Auth（と World）**。Relay は輸送面で差し替え可能（公式リレー／共有リレー／自前）。同一オリジンは HTTP 3 本の便利さであり、relay を同ホストに縛る必然はない。

---

## 3. 画面方針（添付モック寄りのリスト型）

### 3.1 構成

1. **見出し**: Choose where to connect（または同等）
2. **画面副題**: You can change this later in Settings. / あとから Settings で変更できます
3. **Direct connect**: かんたん 1 行 + Connect（新しい接続先の入口）
4. **リスト**:
   * 最上段（または Step1 初回で選択済み）: `FRICK public` / `frick-eldy.com`
   * Recent: 以前の接続先（表示名 + 主に Auth で識別）— **段 B / x0128**。段 A ではプレースホルダでも可
5. **行アクション**: Connect / 削除（FRICK public を消せるかは実装時判断。消しても再追加できるなら可）— 削除は主に x0128
6. **Federation**: `Browse federation` + Coming soon（必須選択にしない）

### 3.2 出さないもの

* `OFFICIAL` / `公式` バッジ
* Step1 での Official vs Federation vs Custom の三択カード強制
* Step1 に最初から 4 欄全部を出すこと

### 3.3 Step1 が出るとき（x007c と揃える）

x007c: **`operator_chosen` 維持のためコールドスタートは Step2**。本メモの「入口」は Step1 本文の話であり、アプリ毎回起動 ≠ Step1 再表示。

| Step1 が出る状況 | リストの主役 | 備考 |
|:---|:---|:---|
| 初回（まだ `operator_chosen` なし） | `FRICK public` 選択済み + 大きい Connect | 段 A（x0126） |
| サインアウト着地など Step1 再表示 | Recent があり得る（段 B / x0128） | 既定プリセット行は残す |
| 通常のコールドスタート（`operator_chosen` 済み） | Step1 を出さない（Step2） | x007c 契約。壊さない |

Recent の永続・一覧配線は **段 B（x0128）**。段 A のリストはプリセット行（+ 将来枠）でよい。

---

## 4. 新しい接続先（Custom）

### 4.1 かんたん（既定）

* 1 フィールド: host / Auth base URL（現行 `expand_custom` 相当）
* 展開プレビューを小さく出す: auth / world / assets / relay（プレビュー自体は段 C / x0127 でよい。段 A は 1 行入力で足りる）
* 成功後の Recent 保存（表示名 + 4 本）は **段 B（x0128）**。段 A/C 単体では「今セッションの endpoints 適用」まで

### 4.2 Advanced（トグル）

| 欄 | 例 |
|:---|:---|
| Auth | `https://auth.example.com` |
| World | `https://world.example.com` |
| Assets | `https://assets.example.com` |
| Relay | `tls/relay.example.com:7447` |

挙動:

* かんたん欄編集 → 4 欄を再展開で上書き
* 4 欄を 1 つでも手編集 → **個別モード**（Connect 時は 4 本をそのまま使う）
* **relay のみ別ホスト**は個別モードの典型ケースとして許可（同一オリジン HTTP + 別 relay）

### 4.3 やらない（当面）

* Custom で `auth.` / `world.` / `assets.` サブドメインを勝手に想像する（Official 専用レイアウト。現行どおり）
* Federation と Custom 詳細フォームの溶融
* 接続プロファイル JSON / ディープリンク貼り付け（将来候補。初期は手入力でよい）

---

## 5. 保証する / しない

| 保証する（目標） | 保証しない（当面） |
|:---|:---|
| 初回ユーザーが 1 アクションで既定入口に入れる | Federation ディレクトリの実接続 |
| 画面上で「公式サーバー」特権を主張しない | `OperatorKind` 識別子のリネーム必須 |
| 自前拠点を 1 行または 4 本で登録できる | 4 URL のヘルスチェック UI 完成度 |
| relay を Auth/World と別ホストにできる | 共有リレーの発見・課金・品質 SLA |
| 接続先はあとから変えられる（Settings / Step1 再選択） | プロファイルの連合公開・相互認証 UI |

Server Operator（Settings・ローカル Host ゲート）は **本メモの接続先選択とは別概念**（x007c 補足どおり）。混同しない。

---

## 6. 実装段階 → スライス

| 段 | スライス | 内容 | ねらい |
|:---|:---|:---|:---|
| **A** | [x0126](../slices/x0126-step1-frick-public-list.md) | 文言・レイアウト: 3 カード → リスト + Direct connect。`FRICK public` / 副題 / 「新しい接続先を作る」。バッジ削除 | 入り口の物語を先に直す |
| **C** | [x0127](../slices/x0127-connection-endpoints-advanced.md) | Advanced 4 欄 + 個別モード。かんたん展開プレビュー。relay 別ホスト | 自前・分離デプロイ |
| **B** | [x0128](../slices/x0128-connection-recent-profiles.md) | Recent 永続化（表示名 + endpoints 4 本）。FRICK public はプリセット行 | Step1 再表示時（サインアウト着地等）の動線。毎回起動≠Step1 |
| **D** | [x0129](../slices/x0129-settings-connection-profile.md) | Settings から接続先変更・プロファイル編集 | 「あとから変更」を実体化 |
| **E** | （未採番） | プロファイル貼り付け / Browse federation 実接続 | 運用者・連合 |

採番順（依存）: **A → C → B → D**（4 欄モデルを Recent より先に載せる）。

---

## 7. 現状コードとの接点（2026-12-04）

* 既定 URL: `OFFICIAL_*` in `operator_prefs.rs`（`*.frick-eldy.com`）— 表示名変更でも定数は運営者エンドポイントとして妥当
* Custom 展開: `expand_custom` — かんたんモードの正本候補。個別 4 本は `Endpoints` をそのまま prefs に持てば足りる見込み
* Step1 UI: `SELECT SERVER OPERATOR` / `OFFICIAL SERVER` 等（`dash/worlds.rs` ほか）— 段 A で差し替え
* `OperatorKind::Federation` は選択可・未接続（現行 stub）— Browse へ退避で維持可

---

## 8. いま決めなくてよいこと

* FRICK public 行を Recent から消したあとの復元 UI の詳細
* 表示名のローカライズ（JA: 「FRICK public」固定か訳すか）
* prefs キー名（`official` → `frick_public` 等のリネーム要否）
* 接続プロファイルのファイル形式・共有 URL
* relay 障害時の自動フォールバック先の製品ポリシー

---

## 9. 一文の物語

> Alchemy はどこでも立てられる。最初の一本として **FRICK public** がある。自分の場所は **新しい接続先を作る**。auth / world / assets はまとめでも分けてもよく、**relay だけ別ホストでもよい**。
