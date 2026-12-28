---
id: s-1257
slug: formula-live-display
status: planned
area: [protocol, host, client, relay]
surface: [desktop, vr]
depends_on: [s-1256, s-1254]
---

# s-1257 — 閲覧を許可された Display の実測値を 3D に表示する

> 対応 Issue: [#1257](https://github.com/FRICK-ELDY/alchemy/issues/1257) · [設計計画](../../memo/protoflux-formula-evolution-plan.md)

**届ける結果：** 作者が選んだ回路の動作を 3D で確認でき、切断やホスト交代で古くなった値を現在値と取り違えない。

## 保証する / しない

- **保証する**：[ホストでの観測](s-1256-formula-host-observation.md) のうち閲覧可能な表示値だけを、相手と対象を限定して送る。閲覧可否が不明な場合は送らない。
- **保証しない**：全員への毎 tick 配信、内部診断・権限判定理由・参照 ID の公開、保存、完全な履歴。

## 実装と完了条件

- [ ] **実装前の判断**：閲覧主体、依存する入力の可視性、宛先の分離、認証・認可、失効、購読数・頻度・バイト上限、既存経路の再利用可否を人と合意する。入力からの派生値も保護できない場合は配信を開始せず [プレビュー](s-1251-formula-display-preview.md) を維持する。
- [ ] 許可された購読だけに最新値を配送する。ホスト世代・グラフ版・購読世代・tick を照合し、逆順、重複、旧版、[ホスト交代](s-1254-formula-handover-compatibility.md) 後の旧値を破棄する。流量超過時は観測を間引き、編集・実行を待たせない。
- [ ] 有効な実測値、期限切れ、未取得、プレビューを識別する。権限喪失・対象削除・退出時は送信を止め、表示とキャッシュを消去する。再許可前に旧購読を復活させない。
- [ ] 許可あり・なしの 2 端末で配送先、再接続、失効、帯域上限、Desktop・XR 表示を確認する。[信頼境界](../../../0_doc/architecture/trust-boundary.md)、[現行コード地図](../../../0_doc/architecture/current/README.md)、保証表と配送契約を更新し、破壊的変更時は `PROTOCOL_PIN` を更新する。
