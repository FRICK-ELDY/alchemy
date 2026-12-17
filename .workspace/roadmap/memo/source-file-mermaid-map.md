# ソースファイルベース Mermaid マップ

> **作成日時**: 2026-12-17 17:35 JST  
> リポジトリ上の実ソースファイル（`.rs` / `.ex` / `.proto` / `.wgsl` / `.json5`）をノードとした構成・依存マップ。  
> フォルダ粒度の正本は `.workspace/0_doc/architecture/current/` を参照。本メモはファイル単位の俯瞰・探索用（テスト・マイグレーション・Mix タスク・`test_support.rs` 等は省略）。

---

## 1. 全体俯瞰（サービス・クレート境界）

> 矢印の向きは「依存側 / 呼び出し側 → 被依存 / 呼び出し先」。`libs` 内のワークスペース内依存はセクション 7 を参照（`ui-*` / `audio-core` は `protocol/` 非依存）。サーバ間 HTTP 通知・JWKS 取得等の実行時矢印の詳細は `.workspace/0_doc/architecture/current/02_runtime_flows.md` を参照。

```mermaid
flowchart TB
  subgraph Shared["shared/ (Elixir 共通)"]
    sh_auth["alchemy_auth_client/lib/"]
    sh_ip["alchemy_client_ip/lib/"]
    sh_rl["alchemy_rate_limit/lib/"]
  end

  subgraph Proto["protocol/ (Rust + Protobuf)"]
    pr_proto["proto/*.proto"]
    pr_lib["src/lib.rs + 各ワイヤ/暗号モジュール"]
    pr_bins["src/bin/* (Elixir Port バイナリ)"]
  end

  subgraph Servers["Elixir サーバ群"]
    auth["auth-server/lib/"]
    assets["assets-server/lib/"]
    world["world-server/lib/"]
  end

  subgraph Relay["Relay / Edge 群"]
    rs["relay-server/config*.json5"]
    ra["relay-agent/src/"]
    wt["wt-gateway/src/"]
  end

  subgraph Client["client/ (Rust Workspace)"]
    app["client/app/src/"]
    host["client/host-server/src/"]
    sim["client/shared-sim/src/"]
    web["client/web-guest/src/"]
    libs["client-core / trust / audio-* / voice-* / ui-* / vcs-store / zenoh-connect"]
  end

  auth --> sh_ip
  auth --> sh_rl
  assets --> Shared
  world --> Shared

  pr_lib --> pr_proto
  pr_bins --> pr_lib
  assets -.->|"Port (BLAKE3 / VCS)"| pr_bins
  world -.->|"Port (ManifestSeal / VoiceReport)"| pr_bins

  ra --> pr_lib
  wt --> pr_lib
  app --> pr_lib
  host --> pr_lib
  sim --> pr_lib
  web --> pr_lib
  libs --> pr_lib

  app <-->|"IPC / Zenoh"| host
  app --> sim
  host --> sim
  app --> libs
  host --> libs
  web --> libs

  app <-->|"HTTPS"| auth
  app <-->|"HTTPS"| assets
  app <-->|"HTTPS"| world
  host <-->|"HTTPS"| world
  app <-->|"Zenoh"| rs
  host <-->|"Zenoh"| rs
  world <-->|"Zenoh"| rs
  web <-->|"WebTransport"| wt
  wt <-->|"Zenoh"| rs
  wt -->|"HTTP Allocate"| ra
```

---

## 2. `protocol/` と `shared/`

```mermaid
flowchart LR
  subgraph ProtoDef["protocol/proto/"]
    p_audio["audio.proto"]
    p_edit["edit.proto"]
    p_input["input_events.proto"]
    p_pres["presence.proto"]
    p_rf["render_frame.proto"]
    p_sm["scene_manifest.proto"]
    p_scrub["scrub.proto"]
    p_sim["sim_state.proto"]
    p_zone["zoning.proto"]
  end

  subgraph ProtoSrc["protocol/src/"]
    p_lib["lib.rs (PROTOCOL_PIN)"]
    p_wire["wire_crypto.rs / wire_aead.rs / audio_wire.rs"]
    p_ctrl["control_plane.rs / host_ipc.rs / generation_gate.rs"]
    p_http["http_pop.rs / decode_limits.rs / port_framing.rs"]
    p_scene["edit_field.rs / item_ref.rs / manifest_seal_json.rs / render_frame_compat.rs"]
    p_simc["sim_capability.rs / space_transport.rs / demo_scene_vector.rs"]
    p_vcs["vcs_object.rs / vcs_object_port.rs / voice_report_intake.rs"]
    p_wt["wt_control.rs / wt_lease.rs / wt_ticket.rs"]
  end

  subgraph ProtoBin["protocol/src/bin/"]
    b_blake3["blake3_hash.rs"]
    b_seal["manifest_seal_hash.rs"]
    b_vcs["vcs_object.rs"]
    b_vr["voice_report_intake.rs"]
    b_demo["demo_scene_vector_yaw_bits.rs"]
  end

  subgraph SharedElixir["shared/"]
    s_ac["alchemy_auth_client/lib/<br/>alchemy_auth_client.ex<br/>alchemy_auth_client/jwks.ex / verify.ex"]
    s_ip["alchemy_client_ip/lib/alchemy_client_ip.ex"]
    s_rl["alchemy_rate_limit/lib/alchemy_rate_limit.ex"]
  end

  p_lib --> ProtoDef
  p_lib --> p_wire
  p_lib --> p_ctrl
  p_lib --> p_http
  p_lib --> p_scene
  p_lib --> p_simc
  p_lib --> p_vcs
  p_lib --> p_wt

  b_vcs --> p_vcs
  b_vcs --> p_http
  b_vr --> p_vcs
  b_vr --> p_http
  b_seal --> p_scene
  b_seal --> p_http
  b_demo --> p_scene
  b_blake3 --> p_http
```

---

## 3. `auth-server/lib/`

```mermaid
flowchart TB
  subgraph AuthWeb["auth-server/lib/auth_web/"]
    aw_ep["endpoint.ex / telemetry.ex / metrics_plug.ex / client_ip.ex"]
    aw_rt["router.ex"]
    aw_plugs["plugs/<br/>authenticate.ex / cors.ex<br/>internal_token.ex / rate_limit.ex"]
    aw_ctrl["controllers/<br/>auth_controller.ex / access_controller.ex<br/>social_controller.ex / jwks_controller.ex<br/>health_controller.ex / error_json.ex"]
  end

  subgraph AuthCore["auth-server/lib/auth/"]
    a_app["application.ex / repo.ex / domain.ex<br/>ready.ex / release.ex / metrics.ex"]
    a_acc["accounts.ex<br/>accounts/user.ex / user_email.ex / age_tier.ex<br/>accounts/account_token.ex / refresh_token.ex / token_revocation.ex<br/>accounts/user_notifier.ex / accounts/changes/* / accounts/validations/*"]
    a_tok["token.ex / token/keys.ex<br/>token_cleanup.ex / password.ex / tos.ex"]
    a_soc["social.ex<br/>social/follow.ex / social/friendship.ex<br/>social/friendship/validate_pair.ex"]
    a_acc_ctl["access.ex / rate_limit.ex / ash_errors.ex"]
    a_mail["mailer.ex / mail_config.ex"]
    a_wn["world_notify.ex<br/>world_notify/dispatcher.ex / world_notify/outbox.ex"]
  end

  aw_ep --> aw_rt --> aw_plugs --> aw_ctrl
  aw_ctrl --> a_acc
  aw_ctrl --> a_tok
  aw_ctrl --> a_soc
  aw_ctrl --> a_acc_ctl
  a_acc --> a_mail
  a_soc --> a_wn
  a_app --> a_tok
  a_app --> a_wn
```

---

## 4. `assets-server/lib/`

```mermaid
flowchart TB
  subgraph AssetsWeb["assets-server/lib/assets_web/"]
    asw_ep["endpoint.ex / telemetry.ex / metrics_plug.ex / client_ip.ex"]
    asw_rt["router.ex"]
    asw_plugs["plugs/<br/>authenticate_user.ex / rate_limit.ex"]
    asw_ctrl["controllers/<br/>blob_controller.ex / drive_controller.ex<br/>vcs_controller.ex / quota_controller.ex<br/>spawn_ticket_controller.ex / jwks_controller.ex<br/>health_controller.ex / fallback_controller.ex"]
  end

  subgraph AssetsCore["assets-server/lib/assets/"]
    as_app["application.ex / repo.ex / repo_read.ex<br/>ready.ex / release.ex / metrics.ex / vault.ex"]
    as_auth["auth/jwks.ex / auth/verify.ex<br/>world/jwks.ex / rate_limit.ex"]
    as_blob["blobs.ex<br/>blobs/cas_object.ex / blobs/blob_ref.ex / blobs/blob_grant.ex"]
    as_cas["cas.ex / cas/backend.ex<br/>cas/local.ex / cas/s3.ex / cas/ex_aws_req.ex<br/>cas/orphan_candidate.ex / cas/orphan_gc.ex"]
    as_drive["drive.ex / drive/node.ex<br/>item_ref.ex / place_read.ex / place_hash_cache.ex"]
    as_vcs["vcs.ex / vcs/repo.ex / vcs/ref.ex / vcs/commit.ex<br/>vcs/commit_parent.ex / vcs/object.ex / vcs/repo_blob.ex<br/>vcs/repo_commit.ex / vcs/blob_origin.ex<br/>vcs/push.ex / vcs/push_gate.ex / vcs/push/validation.ex / vcs/push/writer.ex<br/>vcs/cert.ex / vcs/cert/issuance.ex / vcs/cert/verify.ex"]
    as_port["blake3.ex / blake3/worker.ex<br/>vcs_object.ex / vcs_object/worker.ex"]
    as_quota["quota/quota_ledger.ex / quota/quota_reservation.ex / quota/reserved_reaper.ex"]
    as_quar["quarantine.ex / quarantine/worker.ex<br/>quarantine/header_check_worker.ex / quarantine/noop_worker.ex"]
    as_st["spawn_ticket.ex / spawn_ticket/keys.ex / prefab/payload.ex"]
  end

  asw_ep --> asw_rt --> asw_plugs --> asw_ctrl
  asw_plugs --> as_auth
  asw_ctrl --> as_blob
  asw_ctrl --> as_drive
  asw_ctrl --> as_vcs
  asw_ctrl --> as_quota
  asw_ctrl --> as_st

  as_blob --> as_cas
  as_blob --> as_quar
  as_blob --> as_port
  as_vcs --> as_port
  as_vcs --> as_blob
  as_app --> as_cas
  as_app --> as_quota
```

---

## 5. `world-server/lib/`

```mermaid
flowchart TB
  subgraph WorldWeb["world-server/lib/world_web/"]
    ww_ep["endpoint.ex / telemetry.ex / metrics_plug.ex<br/>cache_body_reader.ex / client_ip.ex"]
    ww_rt["router.ex"]
    ww_plugs["plugs/<br/>authenticate_user.ex / internal_token.ex<br/>rate_limit.ex / defer_voice_report_body.ex<br/>dev_guest_login.ex / web_guest_static.ex"]
    ww_ctrl["controllers/<br/>room_controller.ex / room_host_controller.ex<br/>room_scene_controller.ex / room_place_controller.ex<br/>room_auth_helpers.ex / relation_controller.ex<br/>voice_report_controller.ex / jwks_controller.ex<br/>health_controller.ex / fallback_controller.ex"]
  end

  subgraph WorldRooms["world-server/lib/world/ (rooms)"]
    wr_main["rooms.ex / rooms/room.ex / rooms/catalog.ex<br/>rooms/internal.ex / rooms/owner_quota.ex"]
    wr_lease["rooms/lease.ex / rooms/lease/host_generation.ex<br/>rooms/lease/succession.ex / rooms/host_lease_sweeper.ex"]
    wr_key["rooms/room_key.ex / rooms/room_key/deny_list.ex<br/>rooms/room_key/policy_rotate.ex<br/>rooms/room_key_grace.ex / rooms/room_key_rotator.ex"]
    wr_scene["rooms/scene.ex / rooms/scene/save.ex<br/>rooms/scene/save_patches.ex / rooms/scene/storage.ex"]
  end

  subgraph WorldDomain["world-server/lib/world/ (認証・検証・ネット・モデレーション)"]
    wd_app["application.ex / repo.ex / domain.ex<br/>ready.ex / release.ex / metrics.ex"]
    wd_auth["auth/jwks.ex / auth/verify.ex / assets/jwks.ex<br/>http_pop.ex / http_pop/nonce.ex<br/>token.ex / token/keys.ex / allocation_token.ex<br/>wt_ticket.ex / spawn_ticket.ex / mtls_issuer.ex"]
    wd_access["room_access.ex / room_id.ex / room_participants.ex<br/>auth_access.ex / relation_events.ex<br/>visibility.ex / age_tier.ex / content_rating.ex / tos_version.ex"]
    wd_ver["verifier.ex / verifier/ripple_engine.ex<br/>verifier/default_ripple_engine.ex / verifier/noop_ripple_engine.ex<br/>canonical_manifest.ex / manifest_seal.ex<br/>manifest_seal_hash.ex / manifest_seal_hash/worker.ex<br/>host_attestation.ex / scene_budget.ex"]
    wd_net["network/zenoh/client.ex / network/zenoh/adapter.ex<br/>network/zenoh/zenohex_adapter.ex / network/zenoh/local_stub_adapter.ex<br/>gateway_notify.ex / voice_routing.ex<br/>place_read.ex / place_hashes.ex / protocol.ex"]
    wd_mod["moderation/<br/>voice_reports.ex / voice_reports/intake.ex / voice_reports/purge.ex<br/>voice_report_intake.ex / voice_report_port.ex<br/>voice_report_verifier.ex / voice_report_purger.ex<br/>voice_report_config.ex / verify_slots.ex<br/>issuance_windows.ex / sig_v4.ex / private_file.ex<br/>clip_store.ex / clip_store/local.ex / clip_store/r2.ex / clip_store/unconfigured.ex"]
    wd_aud["audit/connection_audit_log.ex<br/>audit/connection_log_purger.ex"]
  end

  ww_ep --> ww_rt --> ww_plugs --> ww_ctrl
  ww_plugs --> wd_auth
  ww_ctrl --> wr_main
  ww_ctrl --> wr_lease
  ww_ctrl --> wr_key
  ww_ctrl --> wr_scene
  ww_ctrl --> wd_auth
  ww_ctrl --> wd_access
  ww_ctrl --> wd_net
  ww_ctrl --> wd_mod

  wr_scene --> wd_ver
  wr_scene --> wd_net
  wd_mod --> wd_aud
```

---

## 6. `relay-server/` + `relay-agent/` + `wt-gateway/`

```mermaid
flowchart LR
  subgraph RelayServer["relay-server/"]
    rs_cfg["config.json5<br/>config.wan.json5<br/>config.wan.e2e.json5"]
  end

  subgraph RelayAgent["relay-agent/src/"]
    ra_main["main.rs / lib.rs"]
    ra_wt["wt_allocate.rs"]
    ra_obs["metrics.rs / throughput.rs / openssl_version.rs"]
  end

  subgraph WtGateway["wt-gateway/src/"]
    wt_bins["bin/alchemy-wt-gateway.rs<br/>bin/alchemy-wt-gateway-demo.rs<br/>bin/*-smoke.rs / bin/alchemy-wt-jwks-serve.rs"]
    wt_lib["lib.rs / bind.rs / live.rs / metrics.rs"]
    wt_http["internal_http.rs / http_allocate.rs<br/>allocate.rs / origin.rs / csr.rs / sha256_hex.rs"]
    wt_auth["auth.rs / ticket.rs / lease.rs / revoke.rs"]
    wt_sess["join.rs / session.rs / bridge.rs<br/>room_bus.rs / zenoh_open.rs"]
  end

  ra_main --> ra_wt
  ra_main --> ra_obs
  wt_http -.->|"HTTP Allocate"| ra_wt

  wt_bins --> wt_lib
  wt_lib --> wt_http
  wt_lib --> wt_auth
  wt_lib --> wt_sess
  wt_sess <-->|"Zenoh"| rs_cfg
```

---

## 7. `client/` ワークスペース（クレート間依存）

```mermaid
flowchart TB
  app["client/app"]
  host["client/host-server"]
  sim["client/shared-sim"]
  core["client/client-core"]
  trust["client/trust"]
  zc["client/zenoh-connect"]
  vcs["client/vcs-store"]
  uic["client/ui-core"]
  uit["client/ui-text"]
  ac["client/audio-core"]
  aio["client/audio-io"]
  vb["client/voice-bus"]
  vc["client/voice-clip"]
  wg["client/web-guest"]
  e2e["client/e2e-probe"]
  ve2e["client/voice-e2e-probe"]

  app --> sim
  app --> core
  app --> trust
  app --> zc
  app --> uic
  app --> uit
  app --> ac
  app --> aio
  app --> vb
  app --> vc

  host --> sim
  host --> zc

  core --> sim
  trust --> zc
  uit --> uic
  aio --> ac
  vb --> ac
  vb --> aio
  vb --> vc
  wg --> core
  e2e --> zc
  ve2e --> zc
  ve2e --> vb
  ve2e --> aio
  ve2e --> vc
```

---

## 8. `client/shared-sim/src/`

```mermaid
flowchart TB
  ss_lib["lib.rs / ids.rs / spatial.rs / topology.rs<br/>bridge.rs / delta_codec.rs / demo.rs / tape.rs"]

  subgraph SceneStore["scene_store/"]
    st_core["mod.rs / store.rs / registry.rs / cow_tables.rs / sparse_set.rs"]
    st_ops["op.rs / op_chain.rs / patch.rs / duplicate.rs / trash.rs"]
    st_snap["snapshot.rs / room_snapshot.rs / projection.rs<br/>soft_lease.rs / timestamp.rs"]
  end

  subgraph Slot["Slot 階層"]
    sl_graph["slot_graph.rs / slot_undo.rs"]
  end

  subgraph SimExec["Simulation / Physics"]
    sa["sim_arena/<br/>mod.rs / arena.rs"]
    sp["sim_pages/<br/>mod.rs / arena.rs / page.rs / directory.rs<br/>adapter.rs / inertia.rs / math_det.rs / publish.rs"]
    rs["rigid_solver/<br/>mod.rs / solver.rs"]
    xp["xpbd.rs"]
    ar["avatar_rig/<br/>mod.rs / buffer.rs / xpbd_step.rs"]
  end

  subgraph DualAst["dual_ast/"]
    da["mod.rs / ast.rs / kernel.rs"]
  end

  ss_lib --> st_core
  st_core --> st_ops
  st_core --> st_snap
  ss_lib --> sl_graph
  ss_lib --> sa
  ss_lib --> sp
  ss_lib --> rs
  ss_lib --> xp
  ss_lib --> ar
  ss_lib --> da
```

---

## 9. `client/host-server/src/`

```mermaid
flowchart TB
  hs_main["main.rs / lib.rs<br/>host_ipc.rs / host_control.rs / session.rs<br/>metrics.rs / finite.rs / wire_tick.rs / pose_delta.rs<br/>sim_backend.rs / sim_state.rs / scrub.rs<br/>inventory_spawn.rs / inventory_despawn.rs"]

  subgraph HostLoop["host_loop/"]
    hl["mod.rs / tick.rs / gate_pose.rs / edit_apply.rs"]
  end

  subgraph HostSim["sim/"]
    hsim["mod.rs / lifecycle.rs / epoch.rs / mvcc.rs<br/>grab.rs / projection.rs / query.rs / resume.rs"]
  end

  subgraph HostEdit["edit/ & live_edit/"]
    hed["edit/<br/>mod.rs / acl.rs / ops.rs / prefab_batch.rs / save.rs"]
    hle["live_edit/<br/>mod.rs / ops.rs / leases.rs / mirrors.rs<br/>commit_log.rs / snapshot.rs / transport.rs"]
  end

  subgraph HostAuth["room_token/ & セキュリティ"]
    hrt["room_token/<br/>mod.rs / verify.rs / jwks.rs / http.rs / http_pop_client.rs<br/>auth_broker.rs / credential_chain.rs / credential_worker.rs<br/>room_scene.rs / seal_cache.rs / timing.rs"]
    hrate["room_aead.rs / control_rate.rs / intent_rate.rs<br/>kick_evict.rs / presence.rs / snapshot_query.rs"]
  end

  subgraph HostNet["network_worker/"]
    hnw["mod.rs / coordinator.rs / coalesce.rs / types.rs<br/>publish/mod.rs / publish/room.rs / publish/cell.rs / publish/lod.rs"]
  end

  hs_main --> hl
  hs_main --> hed
  hl --> hsim
  hl --> hle
  hl --> hnw
  hs_main --> hrt
  hs_main --> hrate
  hle --> hrate
```

---

## 10. `client/app/src/`

```mermaid
flowchart TB
  app_main["main.rs<br/>host_supervisor.rs / room.rs / personal_space.rs<br/>auth.rs / world_api.rs / social_api.rs / assets_fetch.rs<br/>world_token.rs / jwt_sub.rs / refresh_vault.rs / tos_gate.rs"]

  subgraph AppState["状態・同期・予測・編集"]
    as_sync["epoch_mirror.rs / epoch_view.rs / mvcc_mirror.rs<br/>owned_prediction.rs / pending_edits.rs / pending_local_ops.rs<br/>intent_session.rs / soft_lease_hint.rs / sim_jitter.rs<br/>world_hit.rs / gizmo.rs / inventory.rs / place_read.rs"]
    as_prefs["access_level.rs / content_rating.rs / friend_refresh.rs<br/>operator_prefs.rs / laser_prefs.rs / prefs_path.rs<br/>clipboard.rs / ime_candidates.rs / metrics.rs / turn.rs"]
  end

  subgraph AppBus["bus/ (Zenoh 通信)"]
    ab["mod.rs / wire.rs / input.rs / edit.rs<br/>frame/mod.rs / frame/subscription.rs<br/>manifest.rs / presence.rs / liveliness.rs<br/>audio.rs / audio_env.rs"]
  end

  subgraph AppRender["scene/ & render_wgpu/ & シェーダ"]
    ar_sc["scene/<br/>mod.rs / gpu.rs / mesh_gpu.rs<br/>pose_uniforms.rs / shared_state.rs"]
    ar_rw["render_wgpu/<br/>mod.rs / compute_interp.rs<br/>shaders/mod.rs / shaders/interp.wgsl"]
    ar_mat["mesh.rs / material.rs / lighting.rs / nameplate.rs<br/>asset_decode_budget.rs / shader.wgsl / shader_toon.wgsl"]
  end

  subgraph AppSurface["surface/ (Desktop / XR / XR Emu)"]
    sf_mod["mod.rs / hotswitch.rs / ime_bridge.rs"]
    sf_dt["desktop/<br/>mod.rs / run.rs / winit_handler.rs / app_frame.rs / gpu.rs<br/>grab_laser.rs / locomotion.rs / session_flow.rs<br/>hotswitch_flow.rs / inventory_flow.rs / tos_flow.rs / ime_flow.rs<br/>ime_bridge_win.rs / hud_help.rs / hud_toast.rs / job.rs / support.rs"]
    sf_xr["xr/<br/>mod.rs / backend.rs / loader.rs / input.rs / loco.rs / math.rs<br/>render_model.rs / sample.rs / wgpu_interop.rs / wgpu_overlays.rs / wgpu_session.rs<br/>core/mod.rs / core/frame.rs / core/grab_scale.rs / core/laser.rs / core/ui_sync.rs"]
    sf_xe["xr_emu/<br/>mod.rs / backend.rs / blit.rs / capture.rs<br/>frame_slot.rs / handoff.rs / input.rs / script.rs"]
  end

  subgraph AppUI["system_ui/ & spatial_lens/"]
    ui_sys["system_ui/<br/>mod.rs / dash_panel.rs / dash_sync.rs / connection.rs<br/>dash/*.rs (chrome/home/inventory/metrics/report/room/settings/state/tos/worlds)<br/>click/*.rs (home/nav/settings/step1/voice_report/worlds)<br/>facet.rs / focus.rs / ime.rs / overlay_ime.rs / layout.rs / paint.rs<br/>pointer.rs / pull.rs / rebuild.rs / text_input.rs / keyboard_sink.rs<br/>ui_bridge.rs / inventory_peer.rs / worlds_peer.rs / report_ui.rs / voice_ui.rs"]
    ui_sl["spatial_lens/<br/>mod.rs / controller.rs / binding.rs / frame_view.rs<br/>gpu.rs / glass.rs / hit.rs / laser.rs / lod.rs / msdf.rs / prim.rs<br/>brand.rs / inspector_edit.rs / property_schema.rs / undo_stack.rs<br/>extract/mod.rs / extract/bindings.rs / extract/inspector_fields.rs / extract/layout.rs / extract/state.rs<br/>shaders/mod.rs / shaders/instanced_prim.wgsl / shaders/lod1_plate.wgsl / shaders/mip_blit.wgsl"]
    ui_vk["virtual_keyboard/mod.rs"]
    ui_cr["context_radial/mod.rs"]
  end

  subgraph AppVoice["音声・通報"]
    av["voice_control.rs / voice_block_prefs.rs<br/>voice_report.rs / voice_report_api.rs"]
  end

  app_main --> as_sync
  app_main --> as_prefs
  app_main --> ab
  app_main --> ar_rw
  app_main --> sf_mod
  sf_mod --> sf_dt
  sf_mod --> sf_xr
  sf_mod --> sf_xe
  sf_dt --> ar_sc
  sf_xr --> ar_sc
  ar_sc --> ar_mat
  sf_dt --> ui_sys
  sf_dt --> ui_sl
  sf_dt --> ui_cr
  sf_xr --> ui_sys
  sf_xr --> ui_sl
  sf_xr --> ui_cr
  ui_sys --> ui_vk
  app_main --> av
```

---

## 11. `client/` その他クレート

```mermaid
flowchart LR
  subgraph ClientCore["client/client-core/src/"]
    cc["lib.rs / clock.rs / gizmo.rs / lighting.rs<br/>material.rs / pending_edits.rs / transport.rs<br/>undo_stack.rs / wt_space.rs"]
  end

  subgraph Trust["client/trust/src/"]
    tr["lib.rs / gate.rs / host_attestation.rs<br/>manifest.rs / manifest_seal.rs / world_jwks.rs<br/>bin/trust-probe.rs"]
  end

  subgraph AudioVoice["audio-* & voice-*"]
    ac["audio-core/src/<br/>lib.rs / jitter.rs / limiter.rs / mixer.rs<br/>pitch.rs / send.rs / shield.rs / spatial.rs / speaking.rs"]
    aio["audio-io/src/<br/>lib.rs / backend.rs / cpal_backend.rs / null.rs<br/>codec.rs / engine.rs / error.rs / gate.rs<br/>latency.rs / receive.rs / resample.rs / ring.rs / send.rs"]
    vb["voice-bus/src/<br/>lib.rs / audio.rs / audio_env.rs / audio_rx.rs / audio_tx.rs<br/>friend_cache.rs / peer_presence.rs / voice_control.rs"]
    vc["voice-clip/src/<br/>lib.rs / config.rs / draft.rs / error.rs<br/>pool.rs / ring.rs / stream.rs"]
  end

  subgraph UI["ui-core & ui-text"]
    uic["ui-core/src/<br/>lib.rs / builder.rs / color.rs / event.rs<br/>interaction.rs / node.rs / paint.rs / resp.rs<br/>style.rs / text.rs / theme.rs / tween.rs"]
    uit["ui-text/src/<br/>lib.rs / atlas.rs / chain.rs / icon.rs<br/>layout.rs / line_break.rs / shaper.rs / tier2.rs"]
  end

  subgraph Infra["vcs-store / zenoh-connect / web-guest"]
    vcs["vcs-store/src/<br/>lib.rs / error.rs / remote.rs / store.rs"]
    zc["zenoh-connect/src/<br/>lib.rs / allocate.rs / bin_argv.rs / ephemeral.rs"]
    wg["web-guest/src/<br/>lib.rs / wasm.rs / s0_shell.rs / guest_session.rs<br/>live_join.rs / lease.rs / manifest_gate.rs<br/>session_bounds.rs / canvas_preview.rs<br/>canvas_pose_json.rs / diagnostics.rs"]
  end

  tr --> zc
  uit --> uic
  aio --> ac
  vb --> ac
  vb --> aio
  vb --> vc
  wg --> cc
```
