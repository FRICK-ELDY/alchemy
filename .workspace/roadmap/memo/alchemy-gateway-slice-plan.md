# Alchemy Gateway — 実装スライス分割

2026-12-22 · [体験設計・公開条件](alchemy-gateway-plan.md) · [起票と正本のルール](../README.md#管理ルール)

**最初の到達点は、ネットワークの応答前に、可変サイズのメニューと触れる結晶が出ること。** 先にこの体験を通し、作り込みは後から個別に判断する。

## 使い方

- 以下は起票単位の案。見出しの英字は依存関係を表す**候補 slug** で、スライス ID ではない。各項目の「前提」は直接依存のみ。章順に全項目を待つ必要はない。
- 正式化時は未紐付けの既存 Issue を再確認し、1 Issue = 1 Markdown で [`slices/onboarding/`](../slices/onboarding/) に置く。`depends_on` は実際の Issue 由来の ID に置換する。原則 1 体験 = 1 PR。進捗・測定値は個別スライスにのみ記録する。
- 主担当は onboarding。原則 `area: [client, docs]`。画面は Desktop 先行、共有ロジックは VR 回帰も対象。`world` / `assets` を含む後続は該当領域を追加する。以下のパスは特記なき限り `client/app/src/` 基準。
- [既存の初回画面・Settings の指摘](https://github.com/FRICK-ELDY/alchemy/issues/572) は初期サイズ・認証前設定・戻る・ログイン欄の回帰試験に利用。Voice / Debug 等も含むため、Gateway の一部だけで全件解決扱いにしない。

## 出す順序

1. **まず計測**：`boot-timing` で起動の待ちを分ける。以後、通信待ちの解消、画面寸法、最小の庭を並行して進める。
2. **最初の Desktop デモ**：計測を含む次の 7 件で、通信を 10 秒止めたまま、窓を縦横に変え、結晶を押して足場を一つ出す。庭を素通りして認証にも進める。
   - 起動：`boot-timing` → `async-world-keys` → `async-restore`
   - 画面：`desktop-viewport` → `responsive-welcome`
   - 庭：`boot-timing` 後に `local-garden`、Welcome と合流して `crystal-touch`
3. **入口として公開**：接続先・認証・表示設定・日本語・橋の完成・入退室・メニューの回帰を通す。旧固定寸法を撤去する。XR は独立の実機確認を経て公開する。
4. **再訪の理由を増やす**：Home の実データと空状態を整え、前回の部屋、サムネイル、追加景観を独立に出す。人数公開など運営側の判断が必要な機能は公開条件に含めない。

## A. 待たせない起動

### `boot-timing` — 何を待っているか分かる

- **前提**：なし。`main.rs`、`surface/desktop/{run,winit_handler/lifecycle,gpu}.rs`、初回入力処理。
- **範囲**：プロセス起動、設定・Vault、運営照合・復元、JWKS、GPU、初回 present、メニュー操作可能時点を分離する。庭の追加後に `T_touch` も同じ時計で取れるようにする。外部分析サービスは使わない。
- **完了**：親計画 §4 の試験で初回・再訪を別々に再現でき、欠測を 0 秒と扱わない。端末条件・基準値・暫定予算の採否を残す。機密値なし。起動順はまだ変えない。

### `async-world-keys` — World が応答しなくても入口を操作できる

- **前提**：`boot-timing`。`main.rs`、`scene/shared_state/endpoints_presence.rs`、World 鍵取得の既存経路。
- **範囲**：初回と接続先変更時の同期リフレッシュを表示経路から外す。定期更新との重複を防ぎ、接続先・世代単位で結果を反映。鍵が必要な操作の検証は省略しない。
- **完了**：復元なしで World 応答保留中に Welcome 相当の操作ができる。A→B→A の遅着で鍵を混ぜず、鍵未取得時は検証を要する操作が成功しない。再取得で回復する。

### `async-restore` — 復元中でも庭と手動操作を使える

- **前提**：`async-world-keys`、[s-965](../slices/onboarding/s-965-client-operator-state-isolation.md)、[s-966](../slices/onboarding/s-966-pre-connect-operator-verification.md)。`main.rs`、`api/`、`prefs/operator/`、`surface/desktop/session_flow/`。
- **範囲**：対話起動の復元を UI と並行化。自動送信前の照合を保ち、古い結果を認証・永続化の前に拒否する。手動入力・接続変更・ログアウトを優先。自動 Join はしない。
- **完了**：正常・未確認・不一致・障害・Vault 空・手動ログインとの競合を試験する。通信保留中も操作でき、遅着による画面遷移・資格上書きがない。通常の復元成功時は Home、CI / silent 起動の失敗契約は不変。

## B. 画面に合わせる

### `desktop-viewport` — 表示した位置をそのまま押せる

- **前提**：[x00fa](../slices/x00fa-ui-desktop-hit-f3.md)。`surface/desktop/{mod,gpu,winit_handler/lifecycle,app_frame/ownership_peers}.rs`、`system_ui/{pointer,dash_panel/screen_fit}.rs`。
- **範囲**：初期窓を作業領域から決め、作成・Resize・ScaleFactorChanged を一つの寸法更新に集約。物理 px と論理 dp の相互変換を描画、hit、クリップ、キャッシュで共有。旧ページの移行中は座標変換の境界を明示する。
- **完了**：100/125/150/200% の DPI、モニター間移動、最小化復帰、連続リサイズで四隅・中央の往復誤差が 1 物理 px 以内。再配置は最大 1 回/フレーム。古い絵の位置に hit が残らない。

### `responsive-welcome` — 起動後の主操作が一つに見える

- **前提**：`desktop-viewport`。`system_ui/dash/{worlds/step1,chrome/bars,state/navigation,metrics}.rs`、`click/step1.rs`、`text_input.rs`。
- **範囲**：初回 Step1 本文を Welcome にする。接続先を明記し「はじめる」は既存の接続先適用へ、「別のサーバーに接続」は既存一覧へ。狭幅は上下、広幅は左右に庭の操作領域を確保。利用できないタブを除く。
- **完了**：初回は主操作 1 回で認証へ。クリック・Enter の接続先が一致する。戻るだけでは設定が変わらない。履歴あり・復元済みで余分な Welcome を挟まず、警告・終了・別の接続先に到達できる。

### `responsive-picker` — 小窓でも接続先を選び直せる

- **前提**：`responsive-welcome`、s-965、s-966。`dash/worlds/step1.rs`、`system_ui/{connection,pointer}.rs`、`prefs/operator/`。
- **範囲**：プリセット・履歴・直接入力・詳細表示を段階化。高さで履歴を切り捨てずスクロール可能にする。直接入力を開くまで開発用アドレスを主役にしない。連合の未実装画面は主導線から外す。
- **完了**：長いホスト名、複数履歴、詳細 4 欄、IME、運営不一致の明示リセット、平文確認を同時に扱える。削除と接続の誤発火なし。履歴の保存上限・接続先の信頼判定は変えない。

### `responsive-auth` — サインインと登録で迷わない

- **前提**：`responsive-picker`、`async-restore`。`dash/home/{account,affiliation}.rs`、`dash/tos.rs`、`surface/desktop/ime_flow` 周辺。
- **範囲**：Guest / Friends の空欄を除き、運営名・接続先変更・フォーム・規約・再試行に絞る。戻り先とログアウト後の Login 選択を明示。接続先をまたいで秘密欄を持ち越さない。
- **完了**：登録・ログイン・規約再同意・失敗・戻るをキーボードのみでも完走。IME 変換中の Enter が送信にならず、低い窓でもフォーカス欄と確定操作に届く。所属警告を覆わない。

### `responsive-dash` — 入室前後でメニューの倍率が跳ねない

- **前提**：`desktop-viewport`。`system_ui/dash/{metrics,chrome,settings,home,worlds,inventory,room,report}`、`surface/desktop/winit_handler/redraw.rs`。
- **範囲**：共通の可視領域・スクロール・狭幅の戻る操作を既存ページへ適用。Settings / Room、Inventory / Home、通報・入室モーダルの順で分割 PR 可。配置の変更に限定し、機能追加はしない。
- **完了**：各ページの最終項目・閉じる・戻るに届く。長いデバイス名や警告も読める。モーダル背後を押せず、HUD・トースト・IME が同じ画面領域に収まる。

### `retire-fixed-desktop-dash` — 固定板への依存を終える

- **前提**：`responsive-auth`、`responsive-dash`。Desktop の `UI_CANVAS_*` 参照、整数倍率 fit、静的 surface cache、ポインターの旧経路。
- **範囲**：全 Dash ページの切替後に移行用固定板と二重変換を撤去。独立した Context Radial / 仮想キーボードや 960×540 の試験ケースを機械的に削除しない。
- **完了**：起動から退出まで同じ可変寸法契約を使用。非整数 DPI で表示・IME・クリックが一致。最大寸法でキャッシュ割当上限を守り、変更のないフレームで再ベイクしない。

## C. 最初から触れる庭

### `local-garden` — 未入室でも小さな島と結晶が見える

- **前提**：`boot-timing`、[x007d](../slices/x007d-live-manifest-mesh-remount.md)。`gateway_scene/`（仮）、`surface/desktop/gpu.rs`、`mesh/`。
- **範囲**：同梱の単純形状だけで小島・結晶・台座を描く。共有 mesh とは別の寿命を持ち、メニューより奥に表示。最初から Join / Host 時の非表示と失敗時の復帰を含める。
- **完了**：ネットなし・追加素材なしで見える。庭由来の HTTP、Zenoh、host 起動、共有 Entity はゼロ。描画初期化失敗時はメニューが使える。入室後に庭の draw が残らない。

### `crystal-touch` — 一度押すだけで世界が変化する

- **前提**：`local-garden`、`responsive-welcome`。庭の hit / 状態、Desktop のポインター・キー入力調停。
- **範囲**：庭専用の可視領域で結晶を指す、押す、足場が一つ現れる、やり直す。フォーカス中のキー操作にも対応。画面全体を透明な押下対象にしない。
- **完了**：`T_touch` と反応時間を測る。オフラインでも足場が現れ、同じクリックで接続・視点ロック・共有編集が起きない。入力欄・モーダル・警告を優先し、リサイズ後も結晶の位置で反応する。

### `crystal-bridge` — 自分で橋を完成させられる

- **前提**：`crystal-touch`。庭の可逆な状態遷移と入力所有。
- **範囲**：結晶を台座に置く、順番に橋ができる、対岸が光る。ドラッグ、選択後のクリック、キーボードの三経路を揃える。自動カメラ移動や強制チュートリアルは入れない。
- **完了**：途中解放、範囲外、フォーカス喪失、復元成功、再試行、やり直しを試験。掴みが残らず、途中でも主操作に移れる。動きを減らしても完成が分かる。

### `garden-handoff` — 庭と本物の部屋が混ざらない

- **前提**：`crystal-bridge`、`async-restore`。`surface/desktop/session_flow/`、庭の寿命管理、既存 remount 境界。
- **範囲**：復元中の操作完了、入室待機・取消・失敗、Live、Leave、再入室、ログアウト、終了時の入力・描画・一時資源の切替を統一する。
- **完了**：各遷移を繰り返し、入力二重所有・古い結晶・遅着した素材の再表示・資源の増え続けがない。共有 Save / Undo に庭が入らず、既存の認証・Manifest・Live 判定は不変。

### `garden-scenery` — 余力がある端末でだけ景色が育つ

- **前提**：`garden-handoff`、`gateway-preferences`。同梱素材、非同期準備、GPU 転送、品質選択。
- **範囲**：空の階調、遠景、粒子の順に追加。CPU 準備と GPU 反映を分離し、1 フレームの転送量・常駐量に上限を置く。実時間の背景ぼかしは追加しない。
- **完了**：素材欠落・読み込み中の入室・低負荷設定で最小版が壊れない。初回、操作中、装飾後を同条件で測り、予算超過時は装飾を外して再評価する。

## D. 読みやすさと設定

### `gateway-colors` — ボタンと本文が背景に埋もれない

- **前提**：なし。`client/ui-core/src/{color,theme,builder/controls}.rs`、Dash 静的キャッシュと直接描画。
- **範囲**：既知の色見本を通して sRGB / Linear・透過合成を確認後、主操作の前景色、面、輪郭、フォーカスを役割で分離。見た目だけから二重変換と断定しない。
- **完了**：明暗両方の背景で通常文字のコントラスト比 4.5:1 以上を目標に実測。通常・押下・フォーカス・無効が判別でき、既存の空間 UI を一括で変色させない。

### `gateway-preferences` — 認証前に表示を調整して戻れる

- **前提**：`responsive-welcome`。`dash/settings/`、`click/`、端末の表示設定。
- **範囲**：認証不要の設定だけを開き、動きを減らす・軽量表示・閉じるを提供。FPS など診断値は既定で隠す。認証後の設定全体は開放しない。
- **完了**：Welcome / サインインから開閉して元の画面とフォーカスへ戻れる。再起動後も設定が効き、変更時に送信や接続先変更が起きない。

### `gateway-language` — JA / EN で内容も切り替わる

- **前提**：`responsive-auth`、`gateway-preferences`。`system_ui/click/step1.rs`、表示文言、`ui-text`、端末設定。
- **範囲**：Welcome、接続先、認証、警告、庭の操作説明から言語切替を実用化。ユーザー名・運営名・URL を翻訳しない。全アプリの翻訳は別件。
- **完了**：再起動で選択を保持。日本語・英語・混在名・未翻訳時の代替文言で欠字や操作欠落なし。秘密欄の内容を翻訳・計測に渡さない。

## E. 再訪時の Home

### `home-destinations` — 利用できる行き先が分かる

- **前提**：`responsive-dash`、`async-restore`。`dash/worlds/{main_hub,organizing}.rs`、`dash/home/`。
- **範囲**：既存カタログで「探す」「つくる」を提示し、空・読込中・失敗を区別。所属・主催条件を維持し、未実装のフレンド枠は出さない。新しい API は不要。
- **完了**：公開 0 件、複数件、失敗、主催設定の ON/OFF、認証切れを再現。再試行・庭・許可された Join / Host が選べる。ルームの可視性制限を維持。

### `home-resume` — 前回の部屋に自分で戻れる

- **前提**：`home-destinations`、s-965。`prefs/operator/`、セッション確定処理、Home。
- **範囲**：入室成立時だけ、運営・会員境界内に最小の参照を保存。再訪時に現在の一覧で確認できた場合だけ「前回の続きを楽しむ」を提供する。
- **完了**：別運営の同名ユーザー、同名部屋、権限消失、削除済み、未確認、ログアウトで漏れない。自動入室なし。認証情報や Room Token を履歴に保存しない。

### `catalog-preview` — ID 以外の情報で行き先を選べる

- **前提**：`home-destinations`。`world-server` のカタログと `api/world.rs`、Home。`area` に `world` を追加。
- **範囲**：表示名・短い説明の出所と公開範囲を決め、既存の可視性・年齢判定後の一覧に任意項目として追加する。旧サーバーでは既存表示へ戻す。
- **完了**：新旧 Client / Server の組み合わせ、欠損、長文、非公開、年齢制限を試験。許可されない項目がプレビューからも見えない。

### `catalog-thumbnails` — 画像を待たずにワールドを選べる

- **前提**：`catalog-preview`。World カタログ、許可済みのアセット取得、カード描画。`area` に `world` / `assets` を必要に応じて追加。
- **範囲**：許可された参照のみを可視カードから遅延取得。画像の寸法・バイト数・キャッシュ量を制限する。任意の外部 URL は読まない。
- **完了**：画像なし・破損・遅延でも Join 可能。スクロール、接続変更、ログアウトで別カードや別会員へ画像が残らない。サインイン前の起動経路に読み込みを足さない。

### `connection-status` — 接続の失敗から戻れる

- **前提**：`responsive-picker`、`async-restore`。接続状態、既存の `list_row_ex`、確認・再試行 UI。
- **範囲**：選択した接続先での処理中・応答なし・再試行と運営照合結果を分ける。履歴全件への自動問い合わせはしない。`/health` を「全機能正常」や人数の根拠にしない。
- **完了**：遅延・切替・再試行で古い結果が混ざらず、不明をオフラインと決めつけない。人数やフレンド情報は公開契約が別途決まるまで非表示。

## F. XR での体験

### `xr-dash-viewport` — VR でも無理なく読めて指せる

- **前提**：`responsive-dash`、`responsive-auth`。`surface/xr/core/{mod,frame/lifecycle,frame/ui_pack,frame/dash_actions}.rs`、レイ判定。
- **範囲**：板の物理寸法・距離に応じた論理寸法を描画と入力で共有。VR 密度と仮想キーボードの可視領域を考慮。Desktop のサイズ変更は持ち込まない。
- **完了**：左右のレイで四隅と中央に届く。Desktop ⇄ XR 切替後も論理画面は同じで、入力は片側だけ。Desktop 専用操作には誘導を表示。エミュレーターと実機で確認する。

### `xr-garden` — ログイン前の庭を手で試せる

- **前提**：`xr-dash-viewport`、`garden-handoff`。XR 両眼描画、左右手入力、hotswitch。
- **範囲**：結晶を手で選択し台座に置く。頭部追従の背景移動や自動カメラ演出は使わない。共有ワールドの Grab は呼ばない。
- **完了**：左右眼で位置が一致し、利き手を問わず完成できる。Dash 越しの誤掴み・所有権交代時の押し残りなし。対象 HMD のフレーム予算を実測し、装飾を落としても操作を保つ。

## 共通の完了条件と引退

- Desktop は 480×800、960×540、1280×720、1920×1080、3440×1440 と各ブレークポイント前後を検証。高さ不足、DPI 変更、日本語、マウスとキー操作を含める。テストで固定していた旧配置は、操作到達性・誤入力防止の検証を残して更新する。
- 最初のデモ以降は、親計画 §4 の「応答前に操作可能」を毎回確認。表示だけ速くして hit や入力を遅らせない。Desktop 公開時は A〜D の基本体験（任意の `garden-scenery` を除く）と `home-destinations` を通す。XR は F の実機判定まで同等性を宣言しない。
- 並走開始と撤去の正式スライスに `retires` を記載。`desktop-viewport` → `retire-fixed-desktop-dash` は `desktop-fixed-dash-canvas`、`xr-dash-viewport` は `xr-fixed-dash-canvas`。各 surface で全ページの描画・hit・入力試験とキャッシュ回帰が通ったら旧経路を外す。**目標レビュー：2027-03-31**。未達なら残るページ・理由・次の判定日を該当スライスに残す。
- `responsive-welcome` では旧 `step1-primary-picker`、`local-garden` では `clear-only-onboarding` の通常表示を置換。前者は既存接続全経路への到達、後者は庭の隔離と起動予算を引退条件とし、同じく **2027-03-31** にレビューする。接続先一覧自体、軽量フォールバック、共有 `empty_shell` は撤去しない。
- 既存 [UIX Phase B](alchemy-uix-plan.md) の引退条件・レビュー期日は別管理。新規依存は人の承認を要する。構成・接続・保証の変更時は[更新先](../../0_doc/architecture/current/README.md)に従い正本も同一 PR で更新する。
