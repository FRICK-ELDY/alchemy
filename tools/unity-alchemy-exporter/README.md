# Unity Alchemy Avatar Exporter (`tools/unity-alchemy-exporter/`)

ライセンス: `MPL-2.0`（[`LICENSE`](LICENSE)）

Modular Avatar（NDMF）で衣装・メニュー・PhysBone・lilToon を組んだ VRChat 用アバターを、Unity 上から Alchemy 用 `.glb`（`ALCHEMY_avatar` v1 glTF 拡張付き）へ変換し、Alchemy クライアントへドラッグ＆ドロップしてそのままプレイするための Unity エディタパッケージです。

> **注意**: 本パッケージは VRChat SDK・Modular Avatar・NDMF・lilToon のバイナリ本体を再配布同梱しません。ユーザー既存の Unity プロジェクトに導入済みのパッケージと連携して動作します。

---

## 1. 導入手順（Unity 2022.3 LTS）

1. VRChat Creator Companion（VCC）等で作成した既存のアバタープロジェクトを開きます（Modular Avatar / NDMF / lilToon 導入済み）。
2. Unity メニューの `Window > Package Manager` を開きます。
3. 左上の `+` ボタンから **`Add package from disk...`** を選び、`tools/unity-alchemy-exporter/package.json` を指定します。
4. インポート完了後、メニューバーに **`Tools > Alchemy > Export Avatar (.glb)`** が追加されます。

---

## 2. アバター変換手順

1. シーン上に配置した Modular Avatar 対応アバター（`Animator` が Humanoid 設定済み）を用意します。
2. `Tools > Alchemy > Export Avatar (.glb)` を開きます。
3. **Avatar Root** に対象アバターのルート GameObject を指定し、**`Export to Alchemy (.glb)`** をクリックします。
   - NDMF が導入されている環境では、Modular Avatar（`MA Merge Armature` / `MA Mesh Settings` / `MA Mesh Cutter` / `MA Menu Item` 等）や AAO のビルド処理が完了した直後のスナップショットを対象に書き出せます。
4. 保存先（例: `MyAvatar.glb`）を指定して書き出します。
5. ウィンドウ下部の **Diagnostic Report** に、未対応機能（後述）の警告とフォールバック結果が一覧表示されます。

---

## 3. Alchemy クライアントでの検証・プレイ手順

1. Alchemy クライアントを起動し、編集権限のあるルームへ入室します。
2. 書き出した `.glb` ファイルを Alchemy のウィンドウへドラッグ＆ドロップします（`s-1153`）。
   - クライアント側の `AssetDecodeBudget` および `ALCHEMY_avatar` v1 パーサが fail-closed 検疫を行い、アバターとして視線前方へ召喚します。
3. 召喚されたアバターをクリック（VR ではトリガー）して Context Radial から **「着る / Wear」** を選びます（`s-1154` / `s-1155`）。
4. 以下を確認します:
   - **lilToon**: `liltoon_materials` で書き出した影・リム・アウトライン等のマテリアル表現
   - **揺れ物**: VRC PhysBone 由来の `secondary_chains` が `avatar_rig` XPBD で揺れること
   - **表情・MA トグル**: `expressions` に格納された BlendShape・Submesh 表示切替・排他グループ

---

## 4. 未対応機能と安全フォールバック

| 対象 | 扱い |
|:---|:---|
| lilToon の Fur / Refraction / Gem / AudioLink | 書き出し時に診断警告へ記録し、クラッシュせず安全に無視 |
| Poiyomi / UTS 等のカスタムシェーダー | 診断警告へ記録し、標準 glTF PBR へフォールバック |
| VRC Contact / 複雑 Constraint / カスタム C# スクリプト | 診断警告へ記録し、安全にスキップ |

---

## 5. `ALCHEMY_avatar` v1 契約と共有テストベクタ

- スキーマ仕様: [`Schemas/alchemy_avatar_v1.schema.json`](Schemas/alchemy_avatar_v1.schema.json)
- 共有テストベクタ: [`TestVectors/ma_sample_avatar_v1.json`](TestVectors/ma_sample_avatar_v1.json)
  - Rust 側 `client/client-core/src/avatar_import/alchemy_ext/tests.rs` と同一ファイルで契約同期しています。
