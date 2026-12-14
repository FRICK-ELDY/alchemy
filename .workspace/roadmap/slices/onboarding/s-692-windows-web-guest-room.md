---
id: s-692
slug: windows-web-guest-room
status: done
area: [client, world, auth, relay, protocol, ci]
surface: [desktop, web]
depends_on: [x0169]
---

# s-692 — Windows Client の実ルームにブラウザから入る

[Issue #692](https://github.com/FRICK-ELDY/alchemy/issues/692)

同じ Windows PC で Client が立てたルームへ、別アカウントで Chrome から入り、自分の動きが実 Host から返ってくることを確認できる。

## 保証する

- Docker Desktop の専用 Compose が Auth / World / Assets / relay を起動する。Windows の既存 Client が `host-server.exe` を起動し、ブラウザはそのルームに Guest として入る。
- World の認可と WT ticket、既存 Host の Room Token・Intent 検証を通る。ブラウザは World の Manifest/Host 証明と、Room AEAD・Host 署名を検証した Snapshot/Frame だけを描画する。
- 入室成功は WT 接続だけでなく、Host の署名済み状態に自分の入力 sequence の ACK を確認してから表示する。

## 保証しない

ブラウザでのルーム作成・Host 実行、ネイティブと同等の 3D 表示・音声・XR、LAN/インターネットへの公開、Host 交代・Room 鍵更新をまたぐ自動復帰、ブラウザ E2E の CI 実行。既存 Host は稼働中の Zenoh セッションを証明書更新時に開き直さない。切断後に古い証明書での再接続が拒否された場合、Windows Client から同じルームを再ホストして復旧する。

## 完了条件

- [x] [Windows 手順](../../../../client/web-guest/static/README.md#windows-client-が立てた実ルームに-chrome-で入るs-692)で確認用スタックを起動し、既存の日常スタックを変更しない。
- [x] Windows Client の **Start session** が起動した実 Host に、Windows 上の Chromium と通常版 Chrome（headless 検証）から別ユーザーで参加。方向入力で Host ACK が進み、描画位置が変化する。同一ルームの再ホスト後にも往復を確認。
- [x] Chromium で検証した境界を反映し、[現行コード地図](../../../0_doc/architecture/current/README.md) と [信頼境界](../../../0_doc/architecture/trust-boundary.md) をコードと同じ PR で更新する。
