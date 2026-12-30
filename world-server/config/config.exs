import Config

config :ash, default_string_length_count: :codepoints

config :world,
  ecto_repos: [World.Repo],
  ash_domains: [World.Domain],
  generators: [timestamp_type: :utc_datetime],
  # x0071: structural Room quota per owner (rate limit is separate / temporal).
  max_rooms_per_owner: 32,
  room_token_ttl_seconds: 300,
  # x0080: compute-host heartbeat budget while session is active (Public live).
  host_lease_ttl_seconds: 300,
  # #308: claimed-dormant budget after takeover / handover accept (before first mutate).
  # Longer than live lease so cold `cargo run` host spawn can finish without losing the claim.
  host_claim_ttl_seconds: 900,
  # x0080: HostLeaseSweeper tick interval (ms). 0 disables periodic sweep.
  # Runtime override: HOST_LEASE_SWEEP_MS (see runtime.exs). ExUnit sets 0.
  host_lease_sweep_ms: 15_000,
  # x007e: periodic room_key rotate interval (hours). 0 disables.
  # Runtime override: ROOM_KEY_ROTATE_HOURS (see runtime.exs when present).
  room_key_rotate_hours: 24,
  # x014c: connection-metadata audit log retention (days) + purger tick (ms; 0 disables).
  # ExUnit sets the tick to 0 (tests call `ConnectionAuditLog.purge_older_than/2`).
  connection_audit_retention_days: 90,
  connection_audit_purge_ms: 3_600_000,
  # x0153: voice-report quarantine. Clip + metadata retention (days), sweep tick (ms; 0 disables;
  # ExUnit sets 0), Port pool size, backend (Local = dev/test dir; prod runtime.exs selects R2 or
  # fail-closed Unconfigured). Per-request ceilings live in World.Moderation.VoiceReportConfig.
  voice_report_retention_days: 180,
  voice_report_purge_ms: 3_600_000,
  voice_report_port_partitions: 2,
  voice_report_clip_store: World.Moderation.ClipStore.Local,
  voice_report_clip_dir: "priv/data/voice_report_clips",
  voice_report_intake_bin: nil,
  room_token_issuer: "alchemy-world",
  room_token_audience: "alchemy-room",
  # x004e: Relay Allocation Token (same keys / JWKS; different aud).
  allocation_token_audience: "alchemy-relay",
  # Default relay id embedded in Allocation Token (legacy single-relay fallback when :relays is nil).
  default_relay_id: "alchemy-official",
  default_relay_allocate_url: nil,
  default_relay_connect_url: nil,
  # s-1118: multi-relay nodes (nil = legacy single-relay fallback; list = explicit nodes).
  relays: nil,
  relay_health_check_interval_ms: 10_000,
  relay_health_timeout_ms: 2_000,
  # x0155: WebTransport ticket — `aud` / response `wt_endpoint` = Gateway URI (not a fixed aud).
  # Local single-stack default; prod/runtime: WORLD_WT_ENDPOINT. Ticket TTL ≈ Room Token;
  # renewable_until = now + wt_ticket_renewable_seconds (must be > TTL · design D12).
  wt_endpoint: "https://127.0.0.1:4433/wt",
  wt_ticket_ttl_seconds: 300,
  wt_ticket_renewable_seconds: 28_800,
  # x0167: Guest public shell root (WEB_GUEST_STATIC_DIR). nil = API-only.
  web_guest_static_dir: nil,
  # x015c: world → WT Gateway internal revoke (separate from WT `aud` URI).
  # Dev default is loopback (notify still fires; silent miss if no listener).
  # Override with WORLD_WT_GATEWAY_INTERNAL_URL. Set gateway_notify_mode: :noop to
  # disable. Token: WORLD_WT_GATEWAY_INTERNAL_TOKEN (else auth_internal_token —
  # wider blast radius if leaked; prefer a dedicated Gateway token in prod).
  wt_gateway_internal_url: "http://127.0.0.1:7451",
  gateway_notify_mode: :http,
  room_token_private_key_path: "priv/room_jwt_private.pem",
  room_token_generate_key_on_startup: true,
  # Must match alchemy-protocol `PROTOCOL_PIN` (ManifestSeal hash input · x0039 / x004e).
  protocol_pin: "alchemy-protocol/0.31.0-s1205",
  # x00b5 SpawnTicket: verify assets-issued JWTs (JWKS fetch; issuer must match assets).
  # Local single-stack default (:4004). Multi-env / non-default ports MUST set ASSETS_JWKS_URL
  # (runtime.exs); prod requires it. Silent cross-env trust is #357.
  assets_jwks_url: "http://127.0.0.1:4004/.well-known/jwks.json",
  assets_jwks_fetch_on_start: false,
  assets_jwt_issuer: "alchemy-assets",
  # x0075 / x008d: manifest-seal-hash Port pool (path set in test_helper / env / PATH).
  # Partitions: NOT set here — mix release would bake build-host schedulers_online.
  # Resolved at boot in runtime.exs (or test.exs); Application falls back if unset.
  manifest_seal_hash_bin: nil,
  manifest_seal_hash_call_timeout_ms: 30_000,
  # Slice B.5: Room APIs require auth-server Bearer JWT by default.
  allow_anon_tokens: false,
  auth_jwks_url: "http://127.0.0.1:4002/.well-known/jwks.json",
  auth_jwks_fetch_on_start: true,
  auth_jwt_issuer: "alchemy-auth",
  auth_jwt_audience: "alchemy-platform",
  # x014a: Terms version a user's JWT `tos_version` must equal to get a Room Token / Allocation.
  # Same default as auth-server `tos_version`. Publish order: auth first, then this value
  # (prod: WORLD_REQUIRED_TOS_VERSION; see runtime.exs / trust-boundary.md).
  required_tos_version: "2026-07-03",
  # x0034 S2S — auth_internal_token: dev/test only; prod requires AUTH_INTERNAL_TOKEN
  auth_internal_url: "http://127.0.0.1:4002",
  auth_access_mode: :http,
  trusted_proxies: [],
  # Zenoh control-plane adapter (NIF isolated behind World.Network.Zenoh.Client).
  zenoh_adapter: World.Network.Zenoh.ZenohexAdapter,
  zenoh_connect: "tcp/127.0.0.1:7447",
  # OSS default: permission-based Save ACL via verify_ripple/3 (P1-2).
  # Live Frame Spot-Check is not pursued (plan B). Swap for private plugins.
  ripple_engine: World.Verifier.DefaultRippleEngine,
  # s-966: optional self-declared operator identity (OPERATOR_ID / OPERATOR_DISPLAY_NAME /
  # OPERATOR_HANDLE_DOMAIN). nil = unset; partial or invalid config fails startup.
  operator: nil,
  # s-1115: Exhibit Federation (B->A) defaults (all peers manually registered, flags OFF by default).
  federation_fetch_interval_ms: 60_000,
  federation_exhibit_ttl_seconds: 300,
  federation_allow_insecure_local_endpoints: false,
  federation_public_entry_endpoint: nil,
  federation_seed_peers: []

# x010f: room_token / room_catalog carry optional `:short` (10s floor) for burst 429 (#363).
config :world, World.RateLimit,
  enabled: true,
  limits: %{
    room_create: %{
      ip: %{limit: 30, period_ms: 60_000},
      user: %{limit: 10, period_ms: 60_000}
    },
    room_token: %{
      ip: %{limit: 60, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}},
      user: %{limit: 30, period_ms: 60_000, short: %{limit: 8, period_ms: 10_000}}
    },
    room_visibility: %{
      ip: %{limit: 60, period_ms: 60_000},
      user: %{limit: 30, period_ms: 60_000}
    },
    # x00d2 / x010f: catalog list/show (ACL-heavy reads) + short burst floor.
    room_catalog: %{
      ip: %{limit: 120, period_ms: 60_000, short: %{limit: 20, period_ms: 10_000}},
      user: %{limit: 60, period_ms: 60_000, short: %{limit: 12, period_ms: 10_000}}
    },
    # x00d2: lightweight epoch probe (Room Token; polled ≈15s).
    room_key_epoch: %{
      ip: %{limit: 240, period_ms: 60_000},
      jti: %{limit: 120, period_ms: 60_000}
    },
    # x0084: host Room Token / PlaceRead (seal Port / DB amplification).
    host_seal: %{
      ip: %{limit: 30, period_ms: 60_000},
      jti: %{limit: 15, period_ms: 60_000}
    },
    host_scene: %{
      ip: %{limit: 120, period_ms: 60_000},
      jti: %{limit: 60, period_ms: 60_000}
    },
    place_read: %{
      ip: %{limit: 60, period_ms: 60_000},
      jti: %{limit: 30, period_ms: 60_000}
    },
    # x0153: voice report intake (Port parse + Ed25519 work); short burst floor like room_token.
    voice_report: %{
      ip: %{limit: 20, period_ms: 60_000, short: %{limit: 5, period_ms: 10_000}},
      user: %{limit: 10, period_ms: 60_000, short: %{limit: 3, period_ms: 10_000}}
    },
    # s-966: unauthenticated pre-connect operator metadata (IP only).
    operator_info: %{
      ip: %{limit: 60, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}}
    },
    # s-1115: B-side S2S federated exhibit export (IP only).
    federation_export: %{
      ip: %{limit: 60, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}}
    }
  }

# x006b: PlaceHashCache TTL defaults to room_token_ttl_seconds (JWT lifetime).
# Optional override `:place_hashes_ttl_ms` must be >= that lifetime (enforced in code).

# Rule: :ring so Zenoh callbacks never block when the BEAM mailbox lags.
config :zenohex,
  channel_kind: :ring,
  channel_capacity: 1024

config :world, WorldWeb.Endpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [json: WorldWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: World.PubSub,
  live_view: [signing_salt: "world-slice-b"]

config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id, :jti]

config :phoenix, :json_library, Jason

import_config "#{config_env()}.exs"
