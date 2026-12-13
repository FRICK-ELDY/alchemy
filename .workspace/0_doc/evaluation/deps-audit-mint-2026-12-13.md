# 依存監査メモ — `mint`（2026-12-13）

> 人の承認対象（guardrails・TLS／証明書検証）。本 PR で `1.11.0→1.12.0` へ更新する根拠。
> 承認トリガ: x0155 マージ後の World / Assets CI `mix hex.audit` 赤、およびユーザー依頼「mix hex.audit を対応」。

## 対象

| パッケージ | 旧 | 新 | 勧告（1.11.0 で検出） |
|:---|:---|:---|:---|
| `mint` | 1.11.0 | **1.12.0** | CVE-2026-144982（**CRITICAL**・hostname skip）／CVE-2026-140329（HIGH）／CVE-2026-134902・143856・144881・142018（MEDIUM） |

ロック更新先: `auth-server` / `assets-server` / `world-server` / `shared/alchemy_auth_client`。

修正リリース: Hex `mint 1.12.0`（2026-12-12）。CHANGELOG は上記 6 CVE を同梱修正と明記。

## 到達可能性

### 経路

- **直接**: Alchemy の `lib/` に `Mint.` 呼び出しはなし（検索 0）。
- **間接**: Finch / Req → Mint（HTTP クライアント）。auth / world / assets が外部 JWKS・S2S・Req 経由で TLS クライアントとして使う。

### CVE-2026-144982（CRITICAL）

- 既定 `partial_chain` が trust store 内の **end-entity** をアンカーにすると hostname 検証が飛ばされる。
- **既定 OS trust store（`:public_key.cacerts_get/0`）のみ**ならハンドラはマッチせず影響なし、というのが勧告の注記。
- Alchemy の通常 JWKS / S2S は既定 CA 経路が主で、**現行運用での直接到達は低い**。ただし leaf ピン留めや独自 `:cacerts` を将来／運用で足すと CRITICAL 経路が開く。監査ゲートも 1.11.0 のまま赤。

### その他 5 勧告（DoS / CPU）

- 悪意ある HTTP/1・HTTP/2 ピアに対するクライアント側のバッファ・二次コスト。公開面で「誰でも Mint 接続を張りに来る」わけではないが、**出方向クライアントが不正応答を読む**経路では理論上到達しうる。1.12.0 で一括修正。

## 承認観点

| 観点 | 判断 |
|:---|:---|
| 破壊的 API | minor bump。CHANGELOG 上、leaf-only ピン留めは `unknown_ca` になる（`:ssl` と同型・意図的）。Alchemy は leaf ピン留めを使っていない |
| 暗号・認可境界の弱体化 | なし（検証を厳しくする側。監査ゲートは緩めない） |
| リスク | 上げないことの方が大きい（World / Assets CI と日次 `hex.audit` が赤のまま） |

**結論**: `mint 1.12.0` へ一括更新し、3 サービスの `mix hex.audit` を緑に戻す。

## 検証（ローカル）

```text
world-server / assets-server / auth-server: mix hex.audit → No retired or security advisory packages found
```

注: `shared/alchemy_auth_client` 単体の `mix.lock` には `cowboy` / `cowlib` の別勧告が残るが、当該クレート CI は `hex.audit` を回さず、3 サービス側の audit は緑。本 PR の範囲外。
