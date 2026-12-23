# ai-server（Optional Profile — Mock 検証サービス）

Alchemy の任意起動サービス。**標準構成（`auth-server` / `assets-server` / `world-server` / `client` / `relay-server`）は `ai-server` を一切必要とせず、起動待ち・接続試行・依存を持たない。**

## 保証する / しない

- **保証する**：独立した Elixir/OTP アプリ（外部 Hex 依存なし・MPL-2.0）として、実モデル・ネットワーク・DB・実ユーザー情報なしで起動・一件の模擬応答・取消・停止を再現する。
- **保証しない**：実モデルによる推論品質、対話の永続化、クライアント UI、実ルームへの接続、編集権限。Mock を実モデルとして公開しない。

## 検証用の起動・停止手順

### ビルドと単体・E2E 試験

```powershell
cd ai-server
mix compile --warnings-as-errors
mix escript.build
mix test
```

### 任意起動（親子専用の標準入出力）

```powershell
escript _build/dev/escript/ai_server
```

- 起動後は公開ポートや分散 Erlang を開かず、**標準入力（stdin）と標準出力（stdout）のみ**で親プロセスと通信する。
- **stdout は長さ付き JSON フレーム専用**。診断ログはすべて **stderr** へ出力される。
- **停止方法**：親プロセスが標準入力（stdin）を閉じる（EOF）と、実行中の推論ワーカーを即座に終了・回収したうえで終了コード `0` で終了する。フレーム境界を復元できない不正入力を受信した場合は接続を閉じ、終了コード `1` で終了する。

### 検証用オプション

- `--timeout-ms <正の整数>`: 1 件の推論実行期限（既定: `5000`）
- `--max-frame-bytes <正の整数>`: 1 フレームの最大バイト数（既定: `16384` = 16 KiB）
- `--slow-delay-ms <0 以上の整数>`: `slow_mock_explain` の遅延時間（既定: `150`）

## 最小ワイヤ契約

- フレーミング: `<<length::unsigned-big-integer-size(32), utf8_json::binary-size(length)>>`
  - `length == 0` または `length > max_frame_bytes` はペイロード確保前に拒否し、境界復元不能として接続を閉じる。
- メッセージ: `version`（`1` のみ）・`request_id`・`kind`（`"explain"` または `"cancel"` のみ）・`payload` を必須とし、未知フィールドはすべて拒否する。
- 同時実行数: 最大 1 件・待ち行列なし（処理中の追加 `explain` は `busy` で即時拒否、`cancel` は処理中でも受付）。
- 共有テストデータ: [`testdata/fixtures.json`](testdata/fixtures.json)（正常・遅い応答・取消・拒否の固定入出力例）。
