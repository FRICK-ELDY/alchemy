# Roadmap

縦スライス単位の進捗目次。各 Slice の詳細（保証・Phase・起動）は個別ファイルへ。

## ID 規約（`x` + 16進）

1000 件超を見据え、Slice の正本 ID は次で固定する。

| 項目 | 形式 | 例 |
|:---|:---|:---|
| **ID** | `x` + **4桁ゼロ埋め・小文字** 16進（`0-9a-f` のみ。`g` 以降は不可） | `x0001` … `x00af` → **`x00b0`** … `x03e8`（=1000₁₀）… `xffff` |
| **slug** | kebab-case | `system-ui-dash` |
| **ファイル** | `slices/xNNNN-slug.md` | [`slices/x0007-system-ui-dash.md`](slices/x0007-system-ui-dash.md) |
| **ブランチ** | `feat/xNNNN-slug` | `feat/x0007-system-ui-dash` |
| **見出し** | `# xNNNN — …` | `# x0007 — system_ui ダッシュ` |

- ID は **発行後に変えない**（並べ替え・参照の安定性）。例外: **非 hex 採番の訂正のみ**（例: 誤 `x00ag` → 正 [`x00b0`](slices/x00b0-phase3-sim-state.md)；`0-9a-f` 外の桁は ID として無効）
- 次の空き番号は目次末尾の表記に従う（目次の最大 ID + 1。いまは次 = **`x0155`**）
- 旧 A〜E 表記は互換のための別名。新規文書・ブランチ・コミットでは **`xNNNN` を使う**

### タグ（front matter / ファイル先頭メタ）

| キー | 値 | 説明 |
|:---|:---|:---|
| `id` | `xNNNN` | 必須 |
| `slug` | kebab | 必須 |
| `status` | `planned` / `active` / `done` / `deferred` | 必須 |
| `area` | 複数可 | `auth` `world` `assets` `protocol` `zenoh` `host` `client` `system_ui` `sim` `relay` `launcher` `docs` `ci` |
| `surface` | 任意・複数可 | `desktop` `vr` など |
| `depends_on` | `xNNNN` のリスト | 任意 |

例:

```yaml
id: x0007
slug: system-ui-dash
status: done
area: [client, system_ui]
surface: [desktop]
depends_on: [x0006]
```

### 目次の持ち方

- この README は **直近・現行** を載せる（全件巨大表にしない）
- 詳細はすべて [`slices/`](slices/) 配下
- 件数が増えたら area 別インデックスを追加してよい

## 目次

| ID | 旧称 | 状態 | 要約 | 詳細 |
|:---|:---|:---|:---|:---|
| x0001 | A | done | ローカル Zenoh 縦スライス（Publish → Subscribe → 描画） | [x0001-zenoh-local-frame.md](slices/x0001-zenoh-local-frame.md) |
| x0002 | B | done | Room Token 門番（auth JWT 必須） | [x0002-room-token-gate.md](slices/x0002-room-token-gate.md) |
| x0003 | C-A | done | assets-server 最小（CAS + Quota） | [x0003-assets-cas-quota.md](slices/x0003-assets-cas-quota.md) |
| x0004 | C-B | done | Coin GLB を wgpu 表示 | [x0004-coin-glb-wgpu.md](slices/x0004-coin-glb-wgpu.md) |
| x0005 | C-C | done | Manifest（低頻度）＋ RenderFrame デルタ（高頻度） | [x0005-manifest-delta.md](slices/x0005-manifest-delta.md) |
| x0006 | D | done | Rapier 最小＋ `is_finite`（内部 60Hz / 配信 30Hz） | [x0006-rapier-finite-tick.md](slices/x0006-rapier-finite-tick.md) |
| x0007 | E | done | system_ui ダッシュ（自前 Canvas / ESC） | [x0007-system-ui-dash.md](slices/x0007-system-ui-dash.md) |
| x0008 | — | done | OpenXR 最小（ダッシュ＋Exit / SteamVR） | [x0008-openxr-dash-exit.md](slices/x0008-openxr-dash-exit.md) |
| x0009 | — | done | Desktop Noclip（Manifest loco + WASD） | [x0009-desktop-noclip-loco.md](slices/x0009-desktop-noclip-loco.md) |
| x000a | — | done | VR 親指スティック Noclip（aim 相対） | [x000a-vr-thumbstick-noclip.md](slices/x000a-vr-thumbstick-noclip.md) |
| x000b | — | done | OpenXR Render Model でコントローラ表示 | [x000b-vr-controller-render-models.md](slices/x000b-vr-controller-render-models.md) |
| x000c | — | done | コントローラ GLB baseColor テクスチャ | [x000c-vr-controller-glb-textures.md](slices/x000c-vr-controller-glb-textures.md) |
| x000d | — | done | コントローラ animatable node（トリガー／スティック） | [x000d-vr-controller-animatable-nodes.md](slices/x000d-vr-controller-animatable-nodes.md) |
| x000e | — | done | VR UI レーザーポインタ（簡易・ダッシュ開中） | [x000e-vr-ui-laser-pointer.md](slices/x000e-vr-ui-laser-pointer.md) |
| x000f | — | done | Dash Facet 最小（個人・Pinned Exit・Button hover） | [x000f-dash-facet-minimal.md](slices/x000f-dash-facet-minimal.md) |
| x0010 | — | done | Grabbable ボックス最小（3×3・コライダー・レイヒット） | [x0010-grabbable-boxes.md](slices/x0010-grabbable-boxes.md) |
| x0011 | — | done | Grab hold（XR kinematic 追従・放下） | [x0011-grab-hold.md](slices/x0011-grab-hold.md) |
| x0012 | — | done | Desktop マウスルック（Pointer Lock） | [x0012-desktop-mouse-look.md](slices/x0012-desktop-mouse-look.md) |
| x0013 | — | done | Desktop Grab（RMB・look 前方レイ） | [x0013-desktop-grab.md](slices/x0013-desktop-grab.md) |
| x0014 | — | done | LAN 2-client presence（sub 別 user_root） | [x0014-lan-two-client.md](slices/x0014-lan-two-client.md) |
| x0015 | — | done | Presence 動的スロット割当（最大4・固定マップ廃止） | [x0015-presence-slot-assign.md](slices/x0015-presence-slot-assign.md) |
| x0016 | — | done | Presence スロット解放（Intent 無音 TTL 3s） | [x0016-presence-slot-reclaim.md](slices/x0016-presence-slot-reclaim.md) |
| x0017 | — | done | ROOM_ID → Zenoh キー本配線 | [x0017-room-id-zenoh-keys.md](slices/x0017-room-id-zenoh-keys.md) |
| x0018 | — | done | client アカウント殻（login / logout / 最小 register） | [x0018-client-auth-session.md](slices/x0018-client-auth-session.md) |
| x0019 | — | done | 明示 Leave / Zenoh liveliness | [x0019-explicit-leave-liveliness.md](slices/x0019-explicit-leave-liveliness.md) |
| x001a | — | done | HTTPS 入口（Cloudflare Tunnel） | [x001a-https-edge-tunnel.md](slices/x001a-https-edge-tunnel.md) |
| x001b | — | done | Zenoh WAN（ConoHa zenohd + IP allowlist） | [x001b-zenoh-wan-conoha.md](slices/x001b-zenoh-wan-conoha.md) |
| x001c | — | done | assets CAS → R2（S3 互換バックエンド） | [x001c-assets-cas-r2.md](slices/x001c-assets-cas-r2.md) |
| x001d | — | done | R2 署名 URL 直結（GET 302） | [x001d-assets-r2-presign.md](slices/x001d-assets-r2-presign.md) |
| x001e | — | done | P0 信頼境界（Tunnel prod / host_control / seed / assets CI） | [x001e-p0-trust-boundary.md](slices/x001e-p0-trust-boundary.md) |
| x001f | — | done | Hermetic Compose 縦 E2E（login→token→input→frame） | [x001f-hermetic-compose-e2e.md](slices/x001f-hermetic-compose-e2e.md) |
| x0020 | — | done | Desktop client 手通し（日常スタック正本 + smoke） | [x0020-desktop-handthrough.md](slices/x0020-desktop-handthrough.md) |
| x0021 | — | done | P1 デモゲート（Token refresh / JWKS bg / clamp / host role） | [x0021-p1-demo-gate.md](slices/x0021-p1-demo-gate.md) |
| x0022 | — | done | liveliness セッション紐付け + WAN TLS（P2 前半） | [x0022-liveliness-wan-tls.md](slices/x0022-liveliness-wan-tls.md) |
| x0023 | — | done | P2 後半（session binding / Frame 検証 / snapshot） | [x0023-p2-session-frame.md](slices/x0023-p2-session-frame.md) |
| x0024 | — | done | 配送クラス契約（peer-delivery + frame 欠落→snapshot） | [x0024-delivery-class.md](slices/x0024-delivery-class.md) |
| x0025 | — | done | host_pub 証明（world attestation + Presence host_sig） | [x0025-host-pub-attestation.md](slices/x0025-host-pub-attestation.md) |
| x0026 | — | done | Manifest 全体の world seal（本体改ざん検知・P4 なし） | [x0026-manifest-world-seal.md](slices/x0026-manifest-world-seal.md) |
| x0027 | — | done | SceneManifest 駆動（P4 最小 / D2） | [x0027-manifest-driven.md](slices/x0027-manifest-driven.md) |
| x0028 | — | done | Room 永続（Ash + SQLite / D4） | [x0028-room-persistence.md](slices/x0028-room-persistence.md) |
| x0029 | — | done | RenderFrame 回転 + スケール（E1） | [x0029-renderframe-trs.md](slices/x0029-renderframe-trs.md) |
| x002a | — | done | role → sim capability（D4 残り） | [x002a-role-sim-capability.md](slices/x002a-role-sim-capability.md) |
| x002b | — | done | Grab OBB（描画 TRS 整合） | [x002b-grab-obb.md](slices/x002b-grab-obb.md) |
| x002c | — | done | Manifest 初期 quat + scale | [x002c-manifest-initial-trs.md](slices/x002c-manifest-initial-trs.md) |
| x002d | — | done | P3 衛生（Quota / Refresh / Parsers / audit / `-o` / protoc） | [x002d-p3-hygiene.md](slices/x002d-p3-hygiene.md) |
| x002e | — | done | P3 境界・契約 + ランタイム（ClientIp / room_id / poison / UI worker） | [x002e-p3-boundary-runtime.md](slices/x002e-p3-boundary-runtime.md) |
| x002f | — | done | P3 alchemy_auth_client JWKS 共通化 + undocumented_unsafe deny | [x002f-p3-auth-client-unsafe.md](slices/x002f-p3-auth-client-unsafe.md) |
| x0030 | — | done | shared-sim / EntityKind（P4-2） | [x0030-shared-sim-entity-kind.md](slices/x0030-shared-sim-entity-kind.md) |
| x0031 | — | done | trust-boundary threat model（P4-3） | [x0031-trust-boundary-threat-model.md](slices/x0031-trust-boundary-threat-model.md) |
| x0032 | — | done | launcher 最小実装（P4-4） | [x0032-launcher-minimal.md](slices/x0032-launcher-minimal.md) |
| x0033 | — | done | Follow / Friendship（auth SSoT・相互→申請） | [x0033-friendship-follow.md](slices/x0033-friendship-follow.md) |
| x0034 | — | done | Room visibility + Token 門番（private/friends/public + S2S） | [x0034-visibility-token-gate.md](slices/x0034-visibility-token-gate.md) |
| x0035 | — | done | friends_plus / followers / followers_plus（2hop） | [x0035-visibility-hops.md](slices/x0035-visibility-hops.md) |
| x0036 | — | done | lan 公開範囲（外部・Tunnel 拒否） | [x0036-lan-visibility.md](slices/x0036-lan-visibility.md) |
| x0037 | — | done | client アクセスレベル UI（新規ワールド作成・仮置き） | [x0037-client-access-level-ui.md](slices/x0037-client-access-level-ui.md) |
| x0038 | — | done | 検証失敗は破棄（leave→discard）+ 否定系 E2E | [x0038-leave-to-discard.md](slices/x0038-leave-to-discard.md) |
| x0039 | — | done | canonical ManifestSeal（署名 oracle 廃止） | [x0039-canonical-manifest-seal.md](slices/x0039-canonical-manifest-seal.md) |
| x003a | — | done | generation / revision 単調ゲート（replay 拒否） | [x003a-generation-revision-gate.md](slices/x003a-generation-revision-gate.md) |
| x003b | — | done | decode limit + prod S2S + world テスト DB 隔離 | [x003b-decode-limits-ops-hygiene.md](slices/x003b-decode-limits-ops-hygiene.md) |
| x003c | — | done | ZIP/launcher: Coin mesh は assets DL 必須（ensure + Manifest join republish） | [x003c-assets-required-mesh.md](slices/x003c-assets-required-mesh.md) |
| x003d | — | done | host credential worker 分離（物理ループから HTTP 除去・hard expiry で配信停止） | [x003d-credential-worker.md](slices/x003d-credential-worker.md) |
| x003e | — | done | Room Token `cnf.spk`（session_pub 束縛・P1-4） | [x003e-room-token-cnf.md](slices/x003e-room-token-cnf.md) |
| x003f | — | done | CAS object/ref 分離 + reserved_bytes put 補償（P1-2） | [x003f-cas-object-ref-reserve.md](slices/x003f-cas-object-ref-reserve.md) |
| x0040 | — | done | Intent rate limit + JWKS hard stale（P1-5） | [x0040-intent-rate-jwks-hard-stale.md](slices/x0040-intent-rate-jwks-hard-stale.md) |
| x0041 | — | done | Grab 保持中 aim / offset 距離クランプ（P1-6） | [x0041-grab-hold-aim-clamp.md](slices/x0041-grab-hold-aim-clamp.md) |
| x0042 | — | done | Zenoh network worker（物理から put 分離・P1-3 残り） | [x0042-zenoh-network-worker.md](slices/x0042-zenoh-network-worker.md) |
| x0043 | — | done | `/internal/*` ingress 404 + Social rate limit（P2-2） | [x0043-internal-ingress-social-rl.md](slices/x0043-internal-ingress-social-rl.md) |
| x0044 | — | done | client world_jwks SWR / hard / unknown-kid（P2-3） | [x0044-client-world-jwks-cooldown.md](slices/x0044-client-world-jwks-cooldown.md) |
| x0045 | — | done | host Room Token 否定系テスト（P3-8） | [x0045-room-token-negative-tests.md](slices/x0045-room-token-negative-tests.md) |
| x0046 | — | done | adversarial E2E（偽 Manifest / stale-rev / oversize・P3-1） | [x0046-adversarial-e2e.md](slices/x0046-adversarial-e2e.md) |
| x0047 | — | done | launcher CI + 再起動ポリシー単体テスト（P3-2） | [x0047-launcher-ci-restart-policy.md](slices/x0047-launcher-ci-restart-policy.md) |
| x0048 | — | done | asset error placeholder + HTTP timeout（P3-3） | [x0048-asset-placeholder-http-timeout.md](slices/x0048-asset-placeholder-http-timeout.md) |
| x0049 | — | done | metrics 最小（localhost Prometheus text・P3-4） | [x0049-minimal-metrics.md](slices/x0049-minimal-metrics.md) |
| x004a | — | done | README / roadmap 鮮度（P3-5・vision 本文は x008a） | [x004a-docs-freshness.md](slices/x004a-docs-freshness.md) |
| x004b | — | done | ClientIp 共有化 + HTTP inspect 除去（P3-6） | [x004b-client-ip-shared-inspect.md](slices/x004b-client-ip-shared-inspect.md) |
| x004c | — | done | cargo-fuzz protobuf / JWT（P3-9） | [x004c-cargo-fuzz-protobuf-jwt.md](slices/x004c-cargo-fuzz-protobuf-jwt.md) |
| x004d | — | done | USER_ROOT_SLOTS → Manifest（P3-10・帯は protocol） | [x004d-user-root-slots-manifest.md](slices/x004d-user-root-slots-manifest.md) |
| x004e | — | done | Relay Agent MVP（P2-1: mTLS + Allocation + wire_cap） | [x004e-relay-agent-mvp.md](slices/x004e-relay-agent-mvp.md) |
| x004f | — | done | BlobGrant MVP（P4-5 案 A: 台帳 + grant_required。目標は案 B） | [x004f-blob-grant-mvp.md](slices/x004f-blob-grant-mvp.md) |
| x0050 | — | done | XR swapchain → wgpu（P4-1 / 1/3・clear-only） | [x0050-xr-swapchain-wgpu.md](slices/x0050-xr-swapchain-wgpu.md) |
| x0051 | — | done | XR SceneGpu 一本化（P4-1 / 2/3・dual-eye） | [x0051-xr-scene-gpu-unify.md](slices/x0051-xr-scene-gpu-unify.md) |
| x0052 | — | done | XR vk_loop GPU 削除（P4-1 / 3/3） | [x0052-xr-vk-loop-gpu-remove.md](slices/x0052-xr-vk-loop-gpu-remove.md) |
| x0053 | — | done | XR ↔ Desktop ホットスイッチ（F8 / presence / Settings） | [x0053-xr-desktop-hotswitch.md](slices/x0053-xr-desktop-hotswitch.md) |
| x0054 | — | done | inventory PUT 常時 grant_required（Wave 0） | [x0054-inventory-grant-required-put.md](slices/x0054-inventory-grant-required-put.md) |
| x0055 | — | done | ItemRef blake3 草案（Wave 0） | [x0055-item-ref-blake3-draft.md](slices/x0055-item-ref-blake3-draft.md) |
| x0056 | — | done | shared-sim held Slot（Wave 1） | [x0056-shared-sim-held-slot.md](slices/x0056-shared-sim-held-slot.md) |
| x0057 | — | done | host Grab ↔ held Slot 同期（Wave 1） | [x0057-host-grab-held-slot.md](slices/x0057-host-grab-held-slot.md) |
| x0058 | — | done | StorageVault Personal 薄皮（Wave 1） | [x0058-vault-personal-peel.md](slices/x0058-vault-personal-peel.md) |
| x0059 | — | done | Slot グラフ一般化（Wave 2） | [x0059-slot-graph-general.md](slices/x0059-slot-graph-general.md) |
| x005a | — | done | 渡す・置く（Wave 2） | [x005a-slot-pass-place.md](slices/x005a-slot-pass-place.md) |
| x005b | — | done | Slot セッション undo/redo（Wave 2） | [x005b-slot-session-undo.md](slices/x005b-slot-session-undo.md) |
| x005c | — | done | DriveNode folder/blob（Wave 2） | [x005c-drive-node-folder-blob.md](slices/x005c-drive-node-folder-blob.md) |
| x005d | — | done | DriveNode kind=prefab（Wave 2） | [x005d-drive-node-prefab-kind.md](slices/x005d-drive-node-prefab-kind.md) |
| x005e | — | done | Prefab 論理 Tree スキーマ（Wave 3） | [x005e-prefab-payload-schema.md](slices/x005e-prefab-payload-schema.md) |
| x005f | — | done | インベントリ取り出し spawn（Wave 3） | [x005f-inventory-take-out.md](slices/x005f-inventory-take-out.md) |
| x0060 | — | done | インベントリ戻す Prefab 保存（Wave 3） | [x0060-inventory-put-back.md](slices/x0060-inventory-put-back.md) |
| x0061 | — | done | 退出→再入室→取り出し＝B+2（Wave 3） | [x0061-inventory-rejoin-roundtrip.md](slices/x0061-inventory-rejoin-roundtrip.md) |
| x0062 | — | done | Prefab→VcsRepo 昇格（Wave 4） | [x0062-prefab-promote-vcs.md](slices/x0062-prefab-promote-vcs.md) |
| x0063 | — | done | ItemRef repo@rev（Wave 4） | [x0063-item-ref-repo-rev.md](slices/x0063-item-ref-repo-rev.md) |
| x0064 | — | done | Vcs Branch/Tag 最小（Wave 4） | [x0064-vcs-branch-tag-minimal.md](slices/x0064-vcs-branch-tag-minimal.md) |
| x0065 | — | done | Origin Cert 薄皮＝C+3（Wave 4） | [x0065-origin-cert-thin.md](slices/x0065-origin-cert-thin.md) |
| x0066 | — | done | Ephemeral mTLS（world 発行）+ Zenoh ACL（第1壁 CN / 第2壁 wire_cap） | [x0066-ephemeral-mtls-world-issue.md](slices/x0066-ephemeral-mtls-world-issue.md) |
| x0067 | — | done | zenohd ACL: キー族 put 分離を非対称 ingress/egress + interest で復帰 | [x0067-zenohd-acl-put-family-host-guest.md](slices/x0067-zenohd-acl-put-family-host-guest.md) |
| x0068 | — | done | relay 契約（NotAfter ≈ TTL / JWKS·body bound / CI） | [x0068-relay-mtls-ttl-bound-ci.md](slices/x0068-relay-mtls-ttl-bound-ci.md) |
| x0069 | — | done | 部屋隔離（Room 鍵 AEAD / XChaCha20Poly1305） | [x0069-room-key-aead.md](slices/x0069-room-key-aead.md) |
| x006a | — | done | world-server へ Zenohex 導入（Adapter 隔離 / :ring） | [x006a-world-zenohex-adapter.md](slices/x006a-world-zenohex-adapter.md) |
| x006b | — | done | PlaceRead（場所スコープ読取・seal 連動／案 B 発行境界） | [x006b-place-read-capability.md](slices/x006b-place-read-capability.md) |
| x006c | — | done | BlobGrant 案 B（GET 常時 Grant / PlaceRead） | [x006c-blob-grant-option-b.md](slices/x006c-blob-grant-option-b.md) |
| x006d | — | done | host take-out（Drive HTTP + Inventory UI + Zenoh 制御面） | [x006d-host-take-out-control.md](slices/x006d-host-take-out-control.md) |
| x006e | — | done | Inventory put-back UI（Drive HTTP + scene mesh 選択） | [x006e-inventory-put-back-ui.md](slices/x006e-inventory-put-back-ui.md) |
| x006f | — | done | CAS access → Grant/ref 移設（列廃止・先着固定解消） | [x006f-cas-access-grant-peel.md](slices/x006f-cas-access-grant-peel.md) |
| x0070 | — | done | headless client trust + WAN 否定系 E2E（偽 seal / wildcard） | [x0070-headless-trust-wan-e2e.md](slices/x0070-headless-trust-wan-e2e.md) |
| x0071 | — | done | world rate limit shared 化 + Room per-owner 上限 | [x0071-world-rate-limit-room-cap.md](slices/x0071-world-rate-limit-room-cap.md) |
| x0072 | — | done | launcher discovery（host restart 後 IPC 再通知） | [x0072-launcher-discovery.md](slices/x0072-launcher-discovery.md) |
| x0073 | — | done | P3 衛生（軽い一括: Keys PT / prod publish / launcher deny / smoke） | [x0073-p3-hygiene-easy.md](slices/x0073-p3-hygiene-easy.md) |
| x0074 | — | done | reserved reaper + orphan CAS GC（P2-1） | [x0074-reserved-reaper-orphan-cas-gc.md](slices/x0074-reserved-reaper-orphan-cas-gc.md) |
| x0075 | — | done | BLAKE3 / seal-hash 常駐 Port（P2-2） | [x0075-blake3-seal-hash-port.md](slices/x0075-blake3-seal-hash-port.md) |
| x0076 | — | done | host room_token / client main 保証単位分割（P2-4） | [x0076-guarantee-unit-split.md](slices/x0076-guarantee-unit-split.md) |
| x0077 | — | done | bind 送信元分割（P2-5） | [x0077-bind-source-split.md](slices/x0077-bind-source-split.md) |
| x0078 | — | done | mTLS 鍵 temp の権限・掃除（P2-9） | [x0078-mtls-temp-acl-sweep.md](slices/x0078-mtls-temp-acl-sweep.md) |
| x0079 | — | done | DemoScene 共有テストベクタ（P2-11） | [x0079-demoscene-shared-vector.md](slices/x0079-demoscene-shared-vector.md) |
| x007a | — | done | auth/world/relay metrics + Room Token `jti` 相関（P2-12） | [x007a-metrics-jti-correlation.md](slices/x007a-metrics-jti-correlation.md) |
| x007b | — | done | scene despawn（world DELETE / host Rapier+reseal / Inventory UI） | [x007b-scene-despawn.md](slices/x007b-scene-despawn.md) |
| x007c | — | done | Worlds カタログ / Join・Host 分離（見える・入れる・読める・回す） | [x007c-worlds-catalog-join-host.md](slices/x007c-worlds-catalog-join-host.md) |
| x007d | — | done | Live Manifest mesh remount（MainHub 空シェル + Join 後 assets GET） | [x007d-live-manifest-mesh-remount.md](slices/x007d-live-manifest-mesh-remount.md) |
| x007e | — | done | Room key epoch / revoke-driven rotation（AAD+Token・KeyStale） | [x007e-room-key-epoch.md](slices/x007e-room-key-epoch.md) |
| x007f | — | done | Prefab 多子展開 + XR Inventory 薄皮（Live 解禁・Desktop 委譲） | [x007f-prefab-multi-xr-inventory.md](slices/x007f-prefab-multi-xr-inventory.md) |
| x0080 | — | done | host handover / takeover + session dormant（owner≠計算ホスト） | [x0080-host-handover-and-takeover.md](slices/x0080-host-handover-and-takeover.md) |
| x0081 | — | done | 制御面 session 署名 + world host HTTP PoP（Token を Zenoh から外す） | [x0081-control-plane-pop.md](slices/x0081-control-plane-pop.md) |
| x0082 | — | done | Scene revision CAS（append/delete expected_revision + 409 再試行） | [x0082-scene-revision-cas.md](slices/x0082-scene-revision-cas.md) |
| x0083 | — | done | relay-agent CSR-only（`csr_pem` 必須・`key_pem` 削除・非 loopback 起動拒否） | [x0083-relay-agent-csr-only.md](slices/x0083-relay-agent-csr-only.md) |
| x0084 | — | done | host-token 操作別 rate limit（seal / scene / PlaceRead · IP + `room_id\|jti`） | [x0084-host-token-rate-limit.md](slices/x0084-host-token-rate-limit.md) |
| x0085 | — | done | GLB decode budget（入力/展開 bytes・頂点・index・pixels · 超過は Err/placeholder） | [x0085-glb-decode-budget.md](slices/x0085-glb-decode-budget.md) |
| x0086 | — | done | assets test hermetic（reaper/GC `start: false` + CAS `cas: true` / tmp_dir） | [x0086-assets-test-hermetic.md](slices/x0086-assets-test-hermetic.md) |
| x0087 | — | done | 実 host WAN 一往復 E2E（CSR→credential worker→Frame→trust + 否定系） | [x0087-wan-host-e2e.md](slices/x0087-wan-host-e2e.md) |
| x0088 | — | done | Allocation 主体別 throughput（sub/IP 短長窓 + 429 + metrics） | [x0088-allocation-subject-throughput.md](slices/x0088-allocation-subject-throughput.md) |
| x0089 | — | done | 腐った smoke 削除 + `ci.sh` に `shared/alchemy_*`（P2-8 / P2-9） | [x0089-rotten-smoke-shared-ci.md](slices/x0089-rotten-smoke-shared-ci.md) |
| x008a | — | done | docs 鮮度（client / wan / world 保証表 / vision · P2-10） | [x008a-docs-freshness.md](slices/x008a-docs-freshness.md) |
| x008b | — | done | `/ready`（Repo・Keys・Port）+ blob GET octet-stream/nosniff（P2-2 / P2-3） | [x008b-ready-and-blob-nosniff.md](slices/x008b-ready-and-blob-nosniff.md) |
| x008c | — | done | 共有 JWKS 失敗クールダウン + async miss refresh（P2-5） | [x008c-shared-jwks-fail-cooldown.md](slices/x008c-shared-jwks-fail-cooldown.md) |
| x008d | — | done | BLAKE3 / seal Port プール（PartitionSupervisor · P2-1） | [x008d-blake3-seal-port-pool.md](slices/x008d-blake3-seal-port-pool.md) |
| x008e | — | done | Zero-Base Spatial Lifecycle（Tape / LBVH / XPBD / Bridge + epoch_view） | [x008e-zero-base-spatial-lifecycle.md](slices/x008e-zero-base-spatial-lifecycle.md) |
| x008f | — | done | host 60Hz FrameBridge 配線（Rapier 影並走 · P2-6 一部） | [x008f-host-frame-bridge.md](slices/x008f-host-frame-bridge.md) |
| x0090 | — | done | client Epoch 購読 + SceneGpu 最小 bind（Frame→local pair · compute） | [x0090-client-epoch-scenegpu-bind.md](slices/x0090-client-epoch-scenegpu-bind.md) |
| x0091 | — | done | Epoch `out` → SceneGpu draw（storage TRS · フル active pack） | [x0091-epoch-out-scenegpu-draw.md](slices/x0091-epoch-out-scenegpu-draw.md) |
| x0092 | — | done | camera / loco eye → display TRS（FPS アンカー；TPS/Live は別） | [x0092-eye-display-trs.md](slices/x0092-eye-display-trs.md) |
| x0093 | — | done | XPBD wire 権威へ収束（Rapier 影並走廃止） | [x0093-xpbd-wire-authority.md](slices/x0093-xpbd-wire-authority.md) |
| x0094 | — | done | Hierarchy 仮想 Lens 最小（euler_order → Settings） | [x0094-hierarchy-virtual-lens.md](slices/x0094-hierarchy-virtual-lens.md) |
| x0095 | — | done | wire pose ダブルバッファ置換（P2-6 残り） | [x0095-wire-pose-double-buffer.md](slices/x0095-wire-pose-double-buffer.md) |
| x0096 | — | done | Origin Cert tree/content hash v1（P2-4） | [x0096-origin-cert-content-hash.md](slices/x0096-origin-cert-content-hash.md) |
| x0097 | — | done | Room per-owner 上限厳密化（quota row · P2-11） | [x0097-room-owner-cap-strict.md](slices/x0097-room-owner-cap-strict.md) |
| x0098 | — | done | take-out guest+session / owner_sub（遠隔 owner · P2-7） | [x0098-take-out-owner-session.md](slices/x0098-take-out-owner-session.md) |
| x0099 | — | done | HostLoop::tick 切り出し（P2-6 残り） | [x0099-host-loop-tick.md](slices/x0099-host-loop-tick.md) |
| x009a | — | done | XR loader tempfile 純粋化（P2-12） | [x009a-xr-loader-tempfile-pure.md](slices/x009a-xr-loader-tempfile-pure.md) |
| x009b | — | done | USER_ROOT 帯を Manifest 配（P2-13） | [x009b-user-root-band-manifest.md](slices/x009b-user-root-band-manifest.md) |
| x009c | — | done | bind 全体上限 + session_pub 起点（成功 JWT 返却 · P2-14） | [x009c-bind-global-session-pub.md](slices/x009c-bind-global-session-pub.md) |
| x009d | — | done | canonical scene owner/editor 門番（P0-1 前半 · Phase 0–2） | [x009d-host-delegation-scene-overlay.md](slices/x009d-host-delegation-scene-overlay.md) |
| x009e | — | done | session_overlay + eligible_host（P0-1 後半） | [x009e-session-overlay-eligible-host.md](slices/x009e-session-overlay-eligible-host.md) |
| x009f | — | done | 親 client 資格情報 broker（P0-2） | [x009f-parent-credential-broker.md](slices/x009f-parent-credential-broker.md) |
| x00a0 | — | done | kick / friendship → Room key epoch（P1-1） | [x00a0-kick-epoch-rotate.md](slices/x00a0-kick-epoch-rotate.md) |
| x00a1 | — | done | handover 候補 accept 二段階（P1-4） | [x00a1-handover-accept.md](slices/x00a1-handover-accept.md) |
| x00a2 | — | done | SceneBudget entries/JSON bytes（P1-5） | [x00a2-scene-budget.md](slices/x00a2-scene-budget.md) |
| x00a3 | — | done | MVCC×XPBD Phase 1 scaffold | [x00a3-mvcc-phase1-scaffold.md](slices/x00a3-mvcc-phase1-scaffold.md) |
| x00a4 | — | done | MVCC×XPBD Phase 1 DoD（接触 / page-alloc / リプレイ） | [x00a4-mvcc-phase1-dod.md](slices/x00a4-mvcc-phase1-dod.md) |
| x00a5 | — | done | SoA ホットパス Safe SIMD（`wide` / `glam` · Q5） | [x00a5-soa-safe-simd.md](slices/x00a5-soa-safe-simd.md) |
| x00a6 | — | done | MVCC レイアウト予約 + 真の CoW（Phase 2 ゲート） | [x00a6-mvcc-layout-cow.md](slices/x00a6-mvcc-layout-cow.md) |
| x00a7 | — | done | EntityDirectory + セル越え（Q8 暫定） | [x00a7-entity-directory.md](slices/x00a7-entity-directory.md) |
| x00a8 | — | done | 不等式接触（引き寄せ禁止） | [x00a8-inequality-contact.md](slices/x00a8-inequality-contact.md) |
| x00a9 | — | done | Phase 2 出版土台（ArcSwap / sim_tick） | [x00a9-phase2-publish-foundation.md](slices/x00a9-phase2-publish-foundation.md) |
| x00aa | — | done | Phase 2 sim_tick jitter + PublishedPair 配線 | [x00aa-phase2-sim-jitter.md](slices/x00aa-phase2-sim-jitter.md) |
| x00ab | — | done | 手元予測（Keep / Blend / Snap） | [x00ab-owned-prediction.md](slices/x00ab-owned-prediction.md) |
| x00ac | — | done | HotPhysicsPage `interp.wgsl` + naga 検証 | [x00ac-interp-wgsl.md](slices/x00ac-interp-wgsl.md) |
| x00ad | — | done | Phase 3 着手: host `SimBackend` + 接触オン（P1-2 host） | [x00ad-phase3-host-sim-backend.md](slices/x00ad-phase3-host-sim-backend.md) |
| x00ae | — | done | Phase 3: dirty デルタ codec（`WireDirtyAccumulator`） | [x00ae-phase3-dirty-delta-codec.md](slices/x00ae-phase3-dirty-delta-codec.md) |
| x00af | — | done | Phase 3: PROTOCOL_PIN 一括（sim_tick / holder / release） | [x00af-phase3-protocol-pin.md](slices/x00af-phase3-protocol-pin.md) |
| x00b0 | — | done | Phase 3: `…/sim_state`（計画的 handover + crash fail-closed） | [x00b0-phase3-sim-state.md](slices/x00b0-phase3-sim-state.md) |
| x00b1 | — | done | Phase 3: host dirty 30Hz 本番切替（`WireDirtyAccumulator`） | [x00b1-phase3-dirty-30hz-cutover.md](slices/x00b1-phase3-dirty-30hz-cutover.md) |
| x00b2 | — | done | Phase 3: 確定レーン土台（`…/edit` + Spawn/Despawn 一般化） | [x00b2-phase3-edit-lane-foundation.md](slices/x00b2-phase3-edit-lane-foundation.md) |
| x00b3 | — | done | Phase 3: ライブ Reparent/SetField + FrameBridge（VCS 案 B） | [x00b3-phase3-edit-ops-live-bridge.md](slices/x00b3-phase3-edit-ops-live-bridge.md) |
| x00b4 | — | done | 保存時の子 Grant 必須化（save_prefab / create_prefab_node / promote_prefab / ItemRef repo_rev） | [x00b4-prefab-child-grant-required.md](slices/x00b4-prefab-child-grant-required.md) |
| x00b5 | — | done | 配置時の所有権バインド（SpawnTicket: assets 発行 → world 検証） | [x00b5-spawn-ticket-ownership-binding.md](slices/x00b5-spawn-ticket-ownership-binding.md) |
| x00b6 | — | done | Dash Room タブ（薄い B: Settings/Users/Permissions 枠） | [x00b6-dash-room-tab.md](slices/x00b6-dash-room-tab.md) |
| x00b7 | — | done | overlay→canonical 明示 Save（Room Save Changes） | [x00b7-overlay-canonical-save.md](slices/x00b7-overlay-canonical-save.md) |
| x00b8 | — | done | Save 時 parent / SetField 永続（A） | [x00b8-save-parent-setfield-persist.md](slices/x00b8-save-parent-setfield-persist.md) |
| x00b9 | — | done | Spawn 即 CAS 見直し（C） | [x00b9-spawn-without-live-cas.md](slices/x00b9-spawn-without-live-cas.md) |
| x00ba | — | done | Spatial Lens Uber-SDF / GpuUiPrim 最小 | [x00ba-spatial-lens-uber-sdf.md](slices/x00ba-spatial-lens-uber-sdf.md) |
| x00bb | — | done | Spatial Hierarchy Lens（空間板） | [x00bb-spatial-hierarchy-lens.md](slices/x00bb-spatial-hierarchy-lens.md) |
| x00bc | — | done | Spatial Inspector Zero-String | [x00bc-spatial-inspector-lens.md](slices/x00bc-spatial-inspector-lens.md) |
| x00bd | — | done | 板ヒット + Stickiness 最小 | [x00bd-spatial-panel-hit-stickiness.md](slices/x00bd-spatial-panel-hit-stickiness.md) |
| x00be | — | done | Spatial Interest: cell frame 契約 + dual-publish 基盤 | [x00be-spatial-interest-cell-frame-foundation.md](slices/x00be-spatial-interest-cell-frame-foundation.md) |
| x00bf | — | done | Spatial Interest: client 近傍セル購読（opt-in / 併読） | [x00bf-client-near-cell-frame-sub.md](slices/x00bf-client-near-cell-frame-sub.md) |
| x00c0 | — | done | Spatial Interest: host セル別 dirty フィルタ（複数セル publish） | [x00c0-host-cell-dirty-filter.md](slices/x00c0-host-cell-dirty-filter.md) |
| x00c1 | — | done | Spatial Interest: 自位置追従の cell 購読切替 | [x00c1-client-cell-follow-resub.md](slices/x00c1-client-cell-follow-resub.md) |
| x00c2 | — | done | Spatial Interest: セル退出 remove（host） | [x00c2-cell-exit-remove.md](slices/x00c2-cell-exit-remove.md) |
| x00c3 | — | done | Spatial Interest: 多 cell 同一 tick 合流（Room 依存縮小の第一歩） | [x00c3-multi-cell-same-tick-merge.md](slices/x00c3-multi-cell-same-tick-merge.md) |
| x00c4 | — | done | Spatial Interest: opt-in cell 本線（Room frame 非購読） | [x00c4-opt-in-cell-frame-mainline.md](slices/x00c4-opt-in-cell-frame-mainline.md) |
| x00c5 | — | done | Spatial Interest: 既定 cell 本線（`ALCHEMY_ROOM_FRAME` オプトアウト） | [x00c5-default-cell-frame-mainline.md](slices/x00c5-default-cell-frame-mainline.md) |
| x00c6 | — | done | Spatial Interest: VR delivery 契約（Moore per-key · enter 収束 · 自アバター応答） | [x00c6-spatial-interest-vr-delivery-contract.md](slices/x00c6-spatial-interest-vr-delivery-contract.md) |
| x00c7 | — | done | Spatial Interest: Avatar sync LOD（中距離 `frame/lod` · 粗い格子） | [x00c7-avatar-sync-lod-mid-band.md](slices/x00c7-avatar-sync-lod-mid-band.md) |
| x00c8 | — | done | Spatial VCS: オブジェクト codec（決定的 CBOR · Port） | [x00c8-vcs-object-codec.md](slices/x00c8-vcs-object-codec.md) |
| x00c9 | — | done | Spatial VCS: 内容アドレス DB + promote + Port | [x00c9-vcs-content-addressed.md](slices/x00c9-vcs-content-addressed.md) |
| x00ca | — | done | Origin Cert v2 + 原産地台帳 | [x00ca-origin-cert-v2-origins.md](slices/x00ca-origin-cert-v2-origins.md) |
| x00cb | — | done | VCS visibility / RepoRead / ItemRef / private 404 | [x00cb-vcs-visibility-reporead.md](slices/x00cb-vcs-visibility-reporead.md) |
| x00cc | — | done | VCS push API（negotiate / push / ブランチ保護） | [x00cc-vcs-push.md](slices/x00cc-vcs-push.md) |
| x00cd | — | done | VCS HTTP negotiate/push + 最小 vcs-store | [x00cd-vcs-http-store.md](slices/x00cd-vcs-http-store.md) |
| x00ce | — | done | Context ラジアル Save → Drive put_back | [x00ce-grab-radial-drive-save.md](slices/x00ce-grab-radial-drive-save.md) |
| x00cf | — | done | refresh token → OS vault（P1-6） | [x00cf-refresh-os-vault.md](slices/x00cf-refresh-os-vault.md) |
| x00d0 | — | done | dash / desktop イベント→コマンド分割（P2-1） | [x00d0-desktop-event-command-split.md](slices/x00d0-desktop-event-command-split.md) |
| x00d1 | — | done | P2 衛生一括（docs/release · assets CI `_build` · GLB 寸法先読み） | [x00d1-p2-hygiene-docs-ci-glb.md](slices/x00d1-p2-hygiene-docs-ci-glb.md) |
| x00d2 | — | done | catalog RL + room_key_epoch 軽量 API（P2-2 残・PoP nonce 除く） | [x00d2-catalog-rl-epoch-api.md](slices/x00d2-catalog-rl-epoch-api.md) |
| x00d3 | — | done | relay-agent JWKS ureq 化（P2-7） | [x00d3-relay-agent-ureq-jwks.md](slices/x00d3-relay-agent-ureq-jwks.md) |
| x00d4 | — | done | HTTP PoP nonce（P2-2 完了・skew 内リプレイ封じ） | [x00d4-pop-nonce.md](slices/x00d4-pop-nonce.md) |
| x00d5 | — | done | KeyStale 無停止二相切替 + XR Rejoin（P2-4） | [x00d5-keystale-seamless-rejoin.md](slices/x00d5-keystale-seamless-rejoin.md) |
| x00d6 | — | done | Rooms / FallbackController 分割（P2-8） | [x00d6-rooms-fallback-split.md](slices/x00d6-rooms-fallback-split.md) |
| x00d7 | — | done | social revoke 完了（全 unfollow・影響 owner・outbox；P0-1） | [x00d7-social-revoke-complete.md](slices/x00d7-social-revoke-complete.md) |
| x00d8 | — | done | LBVH O(n) + サブステップ refit（P0-2） | [x00d8-lbvh-o-n-refit.md](slices/x00d8-lbvh-o-n-refit.md) |
| x00d9 | — | done | assets HTTP rate limit + push 同時 1 本（P0-3） | [x00d9-assets-http-rate-limit.md](slices/x00d9-assets-http-rate-limit.md) |
| x00da | — | done | 品質本線 1a: Sim Arena 3 面 scaffold | [x00da-sim-arena-scaffold.md](slices/x00da-sim-arena-scaffold.md) |
| x00db | — | done | 品質本線 1a: 2-Frame Dirty Carry-Over | [x00db-sim-arena-carry-over.md](slices/x00db-sim-arena-carry-over.md) |
| x00dc | — | done | 品質本線 1a 閉じ: Arena ↔ FrameBridge 出版 | [x00dc-sim-arena-bridge-publish.md](slices/x00dc-sim-arena-bridge-publish.md) |
| x00dd | — | done | 品質本線 1b: scene_store SparseSet | [x00dd-scene-store-sparseset.md](slices/x00dd-scene-store-sparseset.md) |
| x00de | — | done | 品質本線 1b: LWW + 循環防止 | [x00de-scene-store-lww-cycle.md](slices/x00de-scene-store-lww-cycle.md) |
| x00df | — | done | 品質本線 1b: SimPatch → Arena Drain | [x00df-scene-store-sim-patch.md](slices/x00df-scene-store-sim-patch.md) |
| x00e0 | — | done | 品質本線 1b: LiveEditLedger facade | [x00e0-live-edit-facade.md](slices/x00e0-live-edit-facade.md) |
| x00e1 | — | done | 品質本線 1b 閉じ: Undo + pending_despawns | [x00e1-scene-store-undo-despawn.md](slices/x00e1-scene-store-undo-despawn.md) |
| x00e2 | — | done | 品質本線 1c: SoftLease 編集ロック | [x00e2-soft-lease-edit-lock.md](slices/x00e2-soft-lease-edit-lock.md) |
| x00e3 | — | done | 品質本線 1c: TRASH_UUID + Trash GC | [x00e3-trash-uuid-gc.md](slices/x00e3-trash-uuid-gc.md) |
| x00e4 | — | done | 品質本線 1c: 3層 ID | [x00e4-three-layer-ids.md](slices/x00e4-three-layer-ids.md) |
| x00e5 | — | done | 品質本線 1c: op_chain_hash + RoomSnapshot 枠 | [x00e5-op-chain-room-snapshot.md](slices/x00e5-op-chain-room-snapshot.md) |
| x00e6 | — | done | 品質本線 1c: PendingLocalOps（app） | [x00e6-pending-local-ops.md](slices/x00e6-pending-local-ops.md) |
| x00e7 | — | done | `mvcc/` → `sim_pages/` 改称 | [x00e7-mvcc-rename-sim-pages.md](slices/x00e7-mvcc-rename-sim-pages.md) |
| x00e8 | — | done | 品質本線 Phase 2: AvatarRigBuffer XPBD | [x00e8-avatar-rig-buffer-xpbd.md](slices/x00e8-avatar-rig-buffer-xpbd.md) |
| x00e9 | — | done | 品質本線 Phase 3: RigidSolver 境界のみ | [x00e9-rigid-solver-boundary.md](slices/x00e9-rigid-solver-boundary.md) |
| x00ea | — | done | 体験本線 L0: Primary レーザー表示ゲート | [x00ea-laser-primary-visibility.md](slices/x00ea-laser-primary-visibility.md) |
| x00eb | — | done | 体験本線 F0-1: TELEPORT → GPU snap | [x00eb-teleport-gpu-snap.md](slices/x00eb-teleport-gpu-snap.md) |
| x00ec | — | done | 体験本線 G0: 軽量ガラス語彙＋板経路布石 | [x00ec-glass-material-g0.md](slices/x00ec-glass-material-g0.md) |
| x00ed | — | done | 体験本線 T1: Static MSDF（ASCII / 数字 / アイコン） | [x00ed-static-msdf-t1.md](slices/x00ed-static-msdf-t1.md) |
| x00ee | — | done | 体験本線 L1: Settings ↔ InteractionLaserConfig | [x00ee-laser-settings-l1.md](slices/x00ee-laser-settings-l1.md) |
| x00ef | — | done | 体験本線 F0-2: Depth Bucket 階層伝播 | [x00ef-depth-bucket-hierarchy.md](slices/x00ef-depth-bucket-hierarchy.md) |
| x00f0 | — | done | 体験本線 F0-3: bitmask edge Observer | [x00f0-bitmask-edge-observer.md](slices/x00f0-bitmask-edge-observer.md) |
| x00f1 | — | done | 体験本線 F0-4: PendingLocalOps 実操作接続 | [x00f1-pending-local-ops-wire.md](slices/x00f1-pending-local-ops-wire.md) |
| x00f2 | — | done | 体験本線 F1-1: Inspector スクラブ → SetField Commit | [x00f2-inspector-setfield-commit.md](slices/x00f2-inspector-setfield-commit.md) |
| x00f3 | — | done | 体験本線 F1-2: SoftLease 見える化 | [x00f3-soft-lease-visibility.md](slices/x00f3-soft-lease-visibility.md) |
| x00f4 | — | done | 体験本線 F1-3: ドラッグ揮発 ↔ Commit 1 回（多軸まとめ） | [x00f4-drag-volatile-commit.md](slices/x00f4-drag-volatile-commit.md) |
| x00f5 | — | done | 体験本線 L2: XR ビーム角度変調スムージング | [x00f5-laser-xr-smooth-l2.md](slices/x00f5-laser-xr-smooth-l2.md) |
| x00f6 | — | reverted | 体験本線 U0: XR 板 Dual（撤回） | [x00f6-dash-plate-u0.md](slices/x00f6-dash-plate-u0.md) |
| x00f7 | — | done | 体験本線 foundation F1: ui-core 新設 | [x00f7-ui-core-f1.md](slices/x00f7-ui-core-f1.md) |
| x00f8 | — | done | 体験本線 foundation F2: 共通インスタンス描画（S1–S4） | [x00f8-ui-instanced-f2.md](slices/x00f8-ui-instanced-f2.md) |
| x00f9 | — | done | 体験本線 foundation F2.5: ui-text T1・同梱フォント・5x7 廃止 | [x00f9-ui-text-f2.5.md](slices/x00f9-ui-text-f2.5.md) |
| x00fa | — | done | 体験本線 foundation F3: Desktop 画面空間・hit 共有・IME 受け口 | [x00fa-ui-desktop-hit-f3.md](slices/x00fa-ui-desktop-hit-f3.md) |
| x00fb | — | done | 体験本線 foundation F4.1: Settings `view`・dirty・ヒット＝描画 | [x00fb-ui-settings-view-f4.md](slices/x00fb-ui-settings-view-f4.md) |
| x00fc | — | done | 体験本線 foundation F4.2: Home / Exit `view` | [x00fc-ui-home-exit-view-f4.md](slices/x00fc-ui-home-exit-view-f4.md) |
| x00fd | — | done | 体験本線 foundation F4.3: MainHub / Room / Inventory / Step1 `view` | [x00fd-ui-mainhub-room-inventory-f4.md](slices/x00fd-ui-mainhub-room-inventory-f4.md) |
| x00fe | — | done | 体験本線 T2/E2-1: CJK Tier2（cosmic-text+etagere・クライアント同梱） | [x00fe-ui-text-cjk-t2.md](slices/x00fe-ui-text-cjk-t2.md) |
| x00ff | — | done | 体験本線 foundation F4 完了: chrome/enter `view`・`paint_adapter`→`paint` | [x00ff-ui-paint-adapter-removal-f4.md](slices/x00ff-ui-paint-adapter-removal-f4.md) |
| x0100 | — | done | 体験本線: context_radial `view`（AdaptedLayout 直構築） | [x0100-ui-context-radial-view.md](slices/x0100-ui-context-radial-view.md) |
| x0101 | — | done | 体験本線: 公式仮想キーボード（Active Focus 文字供給） | [x0101-ui-official-virtual-keyboard.md](slices/x0101-ui-official-virtual-keyboard.md) |
| x0102 | — | done | 体験本線 E2-1: XR IME OS 候補ブリッジ | [x0102-ui-xr-ime-candidate-bridge.md](slices/x0102-ui-xr-ime-candidate-bridge.md) |
| x0103 | — | done | 体験本線 foundation F5.1: Spatial Lens AdaptedLayout view | [x0103-ui-spatial-lens-view-f5.md](slices/x0103-ui-spatial-lens-view-f5.md) |
| x0104 | — | done | 体験本線 foundation F5.2: Spatial UI LOD1 bake | [x0104-ui-lod1-bake-f5.md](slices/x0104-ui-lod1-bake-f5.md) |
| x0105 | — | done | kick 拒否リスト（P1-2） | [x0105-kick-deny-list.md](slices/x0105-kick-deny-list.md) |
| x0106 | — | done | 既定 Epoch 経路の clone/確保削減（P1-1） | [x0106-epoch-clone-reduction.md](slices/x0106-epoch-clone-reduction.md) |
| x0107 | — | done | cell 配信の回復（P1-3: ≤1Hz キーフレーム + 定期 prune） | [x0107-cell-delivery-recovery.md](slices/x0107-cell-delivery-recovery.md) |
| x0108 | — | done | 新ワイヤ経路の E2E（P1-4: Moore cell + ACL 否定系） | [x0108-new-wire-e2e.md](slices/x0108-new-wire-e2e.md) |
| x0109 | — | done | overlay revision を canonical 更新時に 0 へ（P2-2） | [x0109-overlay-rev-canonical-reset.md](slices/x0109-overlay-rev-canonical-reset.md) |
| x010a | — | done | trust-boundary に edit / sim_state / SpawnTicket / VCS 行（P2-6） | [x010a-trust-boundary-edit-sim-spawn-vcs.md](slices/x010a-trust-boundary-edit-sim-spawn-vcs.md) |
| x010b | — | done | assets CI `_build` の状態依存を潰す（P2-3） | [x010b-assets-ci-build-hermetic.md](slices/x010b-assets-ci-build-hermetic.md) |
| x010c | — | done | dash / sim / network_worker 分割（P2-4） | [x010c-dash-sim-network-split.md](slices/x010c-dash-sim-network-split.md) |
| x010d | — | done | XR キーボード前景確認 + 秘密欄直接入力（P0-1 · 2026-12-02） | PR #379（slice ファイル未作成） |
| x010e | — | done | kick × active-host 原子 revoke（P0-2 · 2026-12-02） | [x010e-kick-active-host-revoke.md](slices/x010e-kick-active-host-revoke.md) |
| x010f | — | done | auth / world HTTP 短長窓 rate limit（#363） | [x010f-auth-http-burst-rate-limit.md](slices/x010f-auth-http-burst-rate-limit.md) |
| x0110 | — | done | despawn preflight / 補償（P0-3 · 2026-12-02） | [x0110-despawn-preflight-compensate.md](slices/x0110-despawn-preflight-compensate.md) |
| x0111 | — | done | Dispatcher タイマー 1 本化 + outbox 滞留メトリクス（P0-4 · 2026-12-02） | [x0111-dispatcher-single-timer.md](slices/x0111-dispatcher-single-timer.md) |
| x0112 | — | done | Verifier を波及検証（B 案）へ（P1-1 · 2026-12-02） | [x0112-verifier-ripple-b-plan.md](slices/x0112-verifier-ripple-b-plan.md) |
| x0113 | — | done | lod / edit runtime E2E + ACL CI 配線（P1-2 · 2026-12-02） | [x0113-lod-edit-e2e-acl-ci.md](slices/x0113-lod-edit-e2e-acl-ci.md) |
| x0114 | — | done | auth / world CI 専用 volume（P1-3 · 2026-12-02） | [x0114-auth-world-ci-volumes.md](slices/x0114-auth-world-ci-volumes.md) |
| x0115 | — | done | trust-boundary に kick / outbox 行（P1-4 · 2026-12-02） | [x0115-trust-boundary-kick-outbox.md](slices/x0115-trust-boundary-kick-outbox.md) |
| x0116 | — | done | EpochSheet 引退条件 / sim_pages 期日 / Sheet→Arena 写しコスト（P2-1 · 2026-12-02） | [x0116-sheet-arena-sync-metrics.md](slices/x0116-sheet-arena-sync-metrics.md) |
| x0117 | — | planned | Arena Work 書き正本化（移行 · 2027-01-31 以降） | [x0117-arena-work-write-ssot.md](slices/x0117-arena-work-write-ssot.md) |
| x0118 | — | planned | Ring3 が Arena Published を読む（移行） | [x0118-arena-ring3-published-read.md](slices/x0118-arena-ring3-published-read.md) |
| x0119 | — | planned | EpochSheet 引退 + sim_pages 削除（移行 · 2027-03-31） | [x0119-epoch-sheet-retire-sim-pages-delete.md](slices/x0119-epoch-sheet-retire-sim-pages-delete.md) |
| x011a | — | done | system_ui/desktop 入力経路切り出し + dash/network 次段分割（P2-2 · 2026-12-02） | [x011a-input-dash-network-split.md](slices/x011a-input-dash-network-split.md) |
| x011b | — | done | empty overlay × stride 天井でも scene CAS / 非空 Save で回復（P2-3 · 2026-12-02） | [x011b-overlay-empty-ceiling-recovery.md](slices/x011b-overlay-empty-ceiling-recovery.md) |
| x0120 | — | done | XR FrameCore 切り出し（エミュレータ P0・挙動不変） | [x0120-xr-frame-core.md](slices/x0120-xr-frame-core.md) |
| x0121 | — | done | XR Emulator 起動・対話入力（P1） | [x0121-xr-emulator.md](slices/x0121-xr-emulator.md) |
| x0122 | — | done | XR Emulator スクリプト再生・キャプチャ（P2） | [x0122-xr-emulator-script.md](slices/x0122-xr-emulator-script.md) |
| x0123 | — | done | PCVR XR Organizing: Create→Start + Host Rescue（Desktop 委譲） | [x0123-xr-pcvr-organizing-host.md](slices/x0123-xr-pcvr-organizing-host.md) |
| x0124 | — | done | PCVR XR Worlds HTTP 全般委譲（Refresh/Join/Kick/Takeover） | [x0124-xr-pcvr-worlds-http.md](slices/x0124-xr-pcvr-worlds-http.md) |
| x0125 | — | done | PCVR XR Session Enter オーバーレイ同期（Start ロード） | [x0125-xr-session-enter-overlay.md](slices/x0125-xr-session-enter-overlay.md) |
| x0126 | — | done | Step1: FRICK public リスト入口（文言・レイアウト） | [x0126-step1-frick-public-list.md](slices/x0126-step1-frick-public-list.md) |
| x0127 | — | done | 接続先 Advanced: auth/world/assets/relay 個別（relay 別ホスト可） | [x0127-connection-endpoints-advanced.md](slices/x0127-connection-endpoints-advanced.md) |
| x0128 | — | done | 接続先 Recent（プロファイル一覧の永続） | [x0128-connection-recent-profiles.md](slices/x0128-connection-recent-profiles.md) |
| x0129 | — | done | Settings から接続先を変更・編集 | [x0129-settings-connection-profile.md](slices/x0129-settings-connection-profile.md) |
| x0130 | — | done | Step1 に G0 ガラス見た目を配線（card/control payload） | [x0130-step1-g0-glass-cards.md](slices/x0130-step1-g0-glass-cards.md) |
| x0131 | — | done | Dash G0 横展開（push_field / Settings Conn / chrome） | [x0131-dash-g0-glass-followthrough.md](slices/x0131-dash-g0-glass-followthrough.md) |
| x0132 | — | done | Step1 レイアウト密度（モック寄せ） | [x0132-step1-layout-density.md](slices/x0132-step1-layout-density.md) |
| x0133 | — | done | Theme Accent ティール化 | [x0133-theme-accent-teal.md](slices/x0133-theme-accent-teal.md) |
| x0134 | — | done | Accent CTA 規律（ベタ塗り抑制） | [x0134-accent-cta-discipline.md](slices/x0134-accent-cta-discipline.md) |
| x0135 | — | done | Step1 フローティング・ガラスシェル | [x0135-step1-floating-shell.md](slices/x0135-step1-floating-shell.md) |
| x0136 | — | done | Step1 アイコン atlas（link / server） | [x0136-step1-icon-atlas.md](slices/x0136-step1-icon-atlas.md) |
| x0137 | — | done | Step1 ステッパー＋Alchemy ロゴ帯 | [x0137-step1-stepper-logo.md](slices/x0137-step1-stepper-logo.md) |
| x0138 | — | done | Step1 シェル拡幅・ロゴ拡大・翻訳切替モック | [x0138-step1-locale-shell-widen.md](slices/x0138-step1-locale-shell-widen.md) |
| x0139 | — | done | Step1/Sign in 下バー復活＋タブ無効化 | [x0139-step1-bottom-tabs-lock.md](slices/x0139-step1-bottom-tabs-lock.md) |
| x0140 | — | done | 上バー Synced/Close/× 削除（＋x0139 を main へ） | [x0140-chrome-omit-synced-close.md](slices/x0140-chrome-omit-synced-close.md) |
| x0141 | — | done | 上下バー高さ揃え・タブ横並び・時計中央 | [x0141-chrome-bar-density.md](slices/x0141-chrome-bar-density.md) |
| x0142 | — | done | 上下バー＋中央シェルの余白と角丸 | [x0142-chrome-float-gaps.md](slices/x0142-chrome-float-gaps.md) |
| x0143 | — | active | Step1/Sign in 下バーを共通5タブで無効表示 | [x0143-lock-strip-prune.md](slices/x0143-lock-strip-prune.md) |
| x0144 | — | done | ゾーニングワイヤ列挙（AgeTier / ContentRating） | [x0144-zoning-wire-enums.md](slices/x0144-zoning-wire-enums.md) |
| x0145 | — | done | auth Age Gate + JWT `age_tier` | [x0145-auth-age-tier-jwt.md](slices/x0145-auth-age-tier-jwt.md) |
| x0146 | — | done | world 3段階レーティング門番（カタログ＋入室） | [x0146-world-content-rating-gate.md](slices/x0146-world-content-rating-gate.md) |
| x0147 | — | done | レーティング昇格時の minor 退室 | [x0147-world-rating-promote-evict.md](slices/x0147-world-rating-promote-evict.md) |
| x0148 | — | done | client 未成年ゾーニング UI | [x0148-client-minor-zoning-ui.md](slices/x0148-client-minor-zoning-ui.md) |
| x0149 | — | done | 音声ワイヤ契約＋Ed25519 送信者署名（AudioFrame / Presence spk） | [x0149-audio-wire-contract.md](slices/x0149-audio-wire-contract.md) |
| x014a | — | done | 利用規約バージョン強制＋再同意ゲート（`tos_version`） | [x014a-auth-tos-version-gate.md](slices/x014a-auth-tos-version-gate.md) |
| x014b | — | done | world 音声経路門番（本波は定数 `allow_p2p: false`・フレンド照会なし） | [x014b-world-voice-p2p-gate.md](slices/x014b-world-voice-p2p-gate.md) |
| x014c | — | done | 接続メタデータ監査ログ＋90日自動パージ（`ConnectionAuditLog`） | [x014c-world-connection-audit-log.md](slices/x014c-world-connection-audit-log.md) |
| x014d | — | done | `zenohd` 音声トピック ACL＋`PresenceAssignment.session_pub` 配信 | [x014d-relay-audio-acl-and-presence-spk.md](slices/x014d-relay-audio-acl-and-presence-spk.md) |
| x014e | — | done | Pure Rust 音声 DSP セーフティコア（リミッター・VAD/DTX・近接減衰 0.6m） | [x014e-client-audio-dsp-safety-core.md](slices/x014e-client-audio-dsp-safety-core.md) |
| x014f | — | done | 60秒オンメモリ音声リングバッファ（`VoiceClipRingBuffer`） | [x014f-client-voice-ring-buffer.md](slices/x014f-client-voice-ring-buffer.md) |
| x0150 | — | done | 音声デバイス I/O＋Opus 境界（依存承認済み） | [x0150-client-audio-io-opus-backend.md](slices/x0150-client-audio-io-opus-backend.md) |
| x0151 | — | done | Zenoh 音声送受信バス＋待機音も止めるローカルミュート | [x0151-client-zenoh-voice-bus-and-fast-mute.md](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md) |
| x0152 | — | planned | パーソナルスペース減衰連動＋音声 UI（話者表示・PTT・Safe Mode・永続ブロック）。**Phase 1 done**（フレンド判定・近接シールド結合・Voice UI・minor ロック）／Phase 2–3 planned | [x0152-client-personal-space-and-voice-ui.md](slices/x0152-client-personal-space-and-voice-ui.md) |
| x0153 | — | done | 任意添付の音声通報 API＋帰属検証・隔離保存 | [x0153-world-voice-report-api.md](slices/x0153-world-voice-report-api.md) |
| x0154 | — | active | 即時自衛後の通報 UI＋WAN E2E・実機計測。**Phase 1 done**（Dash 通報 UI・非同期冪等送信）／**Phase 2a done**（`alchemy-voice-bus` 切り出し・Compose WAN 音声 E2E 5 シナリオ）／Phase 2b–2d planned（切断・鍵世代・規約版 E2E・負荷計測・正本文書クローズ） | [x0154-client-voice-report-ui-and-wan-e2e.md](slices/x0154-client-voice-report-ui-and-wan-e2e.md) |
| x012a | — | done | Inspector ネット揮発スクラブ（`…/scrub` → Frame overlay） | [x012a-inspector-net-volatile-scrub.md](slices/x012a-inspector-net-volatile-scrub.md) |

**現在の次:** **[x0143](slices/x0143-lock-strip-prune.md)** locked strip 整理 **active**。並列: Zenoh 音声通話・未成年保護・監査・当事者通報（[x0149](slices/x0149-audio-wire-contract.md) ワイヤ契約〜[x0151](slices/x0151-client-zenoh-voice-bus-and-fast-mute.md) 送受信・ミュートまで **done**・残りは [x0152](slices/x0152-client-personal-space-and-voice-ui.md) Phase 2–3 と [x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md) Phase 2b–2d）[x0149](slices/x0149-audio-wire-contract.md)〜[x0154](slices/x0154-client-voice-report-ui-and-wan-e2e.md)（正本 [Protection_of_Minors_in_Calling_Services.md](Protection_of_Minors_in_Calling_Services.md)；ゾーニング先行 [x0144](slices/x0144-zoning-wire-enums.md)〜[x0148](slices/x0148-client-minor-zoning-ui.md) は **done**）。[x012a](slices/x012a-inspector-net-volatile-scrub.md) Inspector ネット揮発 **done**。PCVR Worlds HTTP 委譲 [x0124](slices/x0124-xr-pcvr-worlds-http.md)／x0123／x0125 **done**。オンボーディング接続先レーン: [x0126](slices/x0126-step1-frick-public-list.md)〜[x0129](slices/x0129-settings-connection-profile.md) **done**。[x0130](slices/x0130-step1-g0-glass-cards.md)〜[x0132](slices/x0132-step1-layout-density.md) Step1 G0／密度 **done**。[x0133](slices/x0133-theme-accent-teal.md)〜[x0142](slices/x0142-chrome-float-gaps.md) Accent／shell／フローティング余白 **done**。XR Emulator P0–P2 **done**。他候補: Grab 離し姿勢 Commit、または **F2** AvatarRig host 配線。品質移行キューは [x0117](slices/x0117-arena-work-write-ssot.md)（**2027-01-31** 以降）。原則 P1〜P6 は [dash_single_board_plan.md](dash_single_board_plan.md) · 設計 [dash_ui_foundation.md](dash_ui_foundation.md)。**Fc 帯は deferred**。品質本線 Phase 1–3 枠は [x00e9](slices/x00e9-rigid-solver-boundary.md) で **クローズ**。
**規模本線**は正本 [spatial_interest.md](spatial_interest.md)（improvement-plan **P3-7**；x00be〜x00c7 **done**）。

次の空き番号は **`x0155`**（`x012a`・`x0130`–`x0154` は採番済）。

## 関連

| 文書 | 内容 |
|:---|:---|
| [ローカル CI](ci.md) | `make ci` など |
| [scene_store_sim_arena.md](scene_store_sim_arena.md) | **品質本線**（Scene Store × Sim Arena / Host-Sequenced CRDT） |
| [feel_edit_experience.md](feel_edit_experience.md) | **体験本線**（体感・編集・レーザー・文字・ガラス Dash・Facet 枠 deferred / UIX） |
| [dash_single_board_plan.md](dash_single_board_plan.md) | Dash 単一空間板差し替え（x00f6 Dual 撤回後・原則 P1〜P6） |
| [dash_ui_foundation.md](dash_ui_foundation.md) | Dash UI 土台の設計正本（描画契約・ページ API・デザインシステム・文字・移植手順・F0〜F5） |
| [user_font_plan.md](user_font_plan.md) | ユーザーフォント（TTF/OTF の検証・ライセンスと共有範囲・ローカルでのアトラス生成） |
| [web_surface_plan.md](web_surface_plan.md) | Web Surface 構想（wasm + WebGPU / WebXR・IME・キャッシュ・未決事項） |
| [spatial_interest.md](spatial_interest.md) | 規模本線（配信の空間インデックス / P3-7） |
| [Protection_of_Minors_in_Calling_Services.md](Protection_of_Minors_in_Calling_Services.md) | 音声通話・未成年保護・ゾーニング（ゾーニング帯 x0144〜x0148・音声セーフティ帯 x0149〜x0154） |
| [archive/2026-11-27/](archive/2026-11-27/) | 旧品質本線（`mvcc_xpbd` / zero_base / review）— 実装指示に使わない |
| [inventory-ladder.md](inventory-ladder.md) | インベントリ B+2→C+3 交互ラダー |
| [assets-vcs-draft.md](../0_doc/architecture/assets-vcs-draft.md) | assets VCS 設計たたき台（ローカル → push → PR・公開範囲・market 境界・所有権の防御） |
| [backlog-priority-2026-11-04.md](backlog-priority-2026-11-04.md) | 未完了帯の優先度ビュー（2026-11-04） |
| [x006a-zenohex-intro-spec.md](x006a-zenohex-intro-spec.md) | x006a 入力仕様（Adapter / :ring / stub；読み替え注記付き） |
| [architecture/overview.md](../0_doc/architecture/overview.md) | 目標アーキテクチャ |
| [README.md](../../README.md) | リポジトリ入口・起動手順 |

## 管理ルール

- **1 Slice = 1 ファイル**（`slices/xNNNN-slug.md`。保証する／しない・Phase・起動をそのファイルに閉じる）
- 状態が変わったら **この目次の表** と当該 Slice ファイルの両方を更新する
- 新 Slice は **`xNNNN` を採番**し `slices/xNNNN-slug.md` を追加、目次行を足す
- ブランチ名は `feat/xNNNN-slug`
- アーキテクチャ正本へのリンクは `../../0_doc/architecture/`（slices 内から）を使う
- 新しい Zenoh キー族・HTTP 門番・IPC を足す／変えるスライスは、完了条件に **[trust-boundary.md](../0_doc/architecture/trust-boundary.md) の該当行**（追記または現状防御・非保証の更新）を含める
- クレート（`client/*`・`protocol/` の bin 等。依存の向きの変更を含む）、サーバの `lib` 直下モジュール群・Application の子プロセス・HTTP ルート、`.proto` と `protocol/src` の公開モジュール、実行時経路（HTTP・Zenoh キー族・IPC・Port）を増やす／変える／削除するスライスは、完了条件に **[現行コード地図 `architecture/current/`](../0_doc/architecture/current/README.md) の該当箇所の更新**を含める（更新先は同 README の表）
- 保証表（`architecture/*.md` の「保証する / しない」）は **「現行の範囲」と「まだ保証しない UX・運用水準」を分けて書く**。実装が入ったら、その経路を指す「非保証」を同じスライスで直す（残すのは、まだ実装されていない範囲だけ）
