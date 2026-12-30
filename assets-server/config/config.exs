import Config

config :assets,
  ecto_repos: [Assets.Repo],
  generators: [timestamp_type: :utc_datetime],
  # x00d9 / x004b: Tunnel peers listed here so CF-Connecting-IP / XFF are trusted.
  trusted_proxies: [],
  cas_backend: :local,
  cas_path: "priv/cas",
  cas_s3: %{
    bucket: nil,
    host: nil,
    access_key_id: nil,
    secret_access_key: nil,
    region: "auto",
    prefix: "cas/",
    presign_ttl_seconds: 300
  },
  quota_limit_bytes: 1_073_741_824,
  # x0074: reserved reaper + orphan CAS GC (GenServer; no Oban)
  quota_reservation_ttl_seconds: 900,
  quota_reserved_reaper_interval_ms: 300_000,
  # x0086: false in test so timers never race Sandbox / shared CAS
  quota_reserved_reaper_start: true,
  orphan_cas_grace_seconds: 1_800,
  orphan_cas_gc_interval_ms: 3_600_000,
  orphan_cas_gc_enabled: true,
  orphan_cas_gc_start: true,
  orphan_cas_gc_max_per_run: 100,
  auth_jwks_url: "http://127.0.0.1:4002/.well-known/jwks.json",
  auth_jwks_fetch_on_start: true,
  auth_jwt_issuer: "alchemy-auth",
  auth_jwt_audience: "alchemy-platform",
  # x006b PlaceRead: world JWKS + place_hashes base (nil = PlaceRead path inactive until set)
  world_jwks_url: "http://127.0.0.1:4003/.well-known/jwks.json",
  world_jwks_fetch_on_start: false,
  world_base_url: "http://127.0.0.1:4003",
  world_jwt_issuer: "alchemy-world",
  # Keep in sync with world `:room_token_ttl_seconds` (×1000). Override both together
  # via PLACE_HASHES_TTL_FLOOR_MS / world room_token_ttl_seconds when changing JWT life.
  place_hashes_ttl_floor_ms: 300_000,
  place_read_verify_ttl_ms: 5_000,
  place_read_verify_cache_max: 4_096,
  # x00ca / s-1203 Origin Cert v2 Ed25519 key (PKCS#8 PEM) and kid.
  # Dev/test default: relative path → Mix project root.
  # Production: runtime.exs requires absolute ORIGIN_CERT_PRIVATE_KEY_PATH
  # and disables generate_key_on_startup unless ORIGIN_CERT_GENERATE_KEY=true.
  cert_signing_kid: "default",
  cert_signing_private_key_path: "priv/origin_cert_private.pem",
  cert_signing_generate_key_on_startup: true,
  # x00b5 SpawnTicket (RS256; separate from Origin Cert Ed25519).
  # Dev/test default: relative path → Mix project root (source priv/, #365).
  # Production: runtime.exs requires absolute SPAWN_TICKET_PRIVATE_KEY_PATH
  # and disables generate_key_on_startup unless SPAWN_TICKET_GENERATE_KEY=true.
  spawn_ticket_issuer: "alchemy-assets",
  spawn_ticket_ttl_seconds: 60,
  spawn_ticket_max_blake3s: 32,
  spawn_ticket_private_key_path: "priv/spawn_ticket_private.pem",
  spawn_ticket_generate_key_on_startup: true,
  max_upload_bytes: 100_000_000,
  # x0075 / x008d: blake3-hash Port pool (nil bin = PATH / BLAKE3_HASH_BIN / test_helper).
  # Partitions: NOT set here — mix release would bake build-host schedulers_online.
  # Resolved at boot in runtime.exs (or test.exs); Application falls back if unset.
  blake3_hash_bin: nil,
  blake3_hash_call_timeout_ms: 30_000,
  # x00c9: vcs-object Port pool (nil bin = PATH / VCS_OBJECT_BIN / test_helper).
  vcs_object_bin: nil,
  vcs_object_call_timeout_ms: 30_000,
  # 1 MiB object + JSON overhead (matches protocol SERVE_MAX_LEN default).
  vcs_object_max_len: 1_114_112,
  # OSS default: header-only quarantine. Proprietary pgvector workers inject here.
  quarantine_worker: Assets.Quarantine.HeaderCheckWorker,
  # s-966: optional self-declared operator identity (OPERATOR_ID / OPERATOR_DISPLAY_NAME /
  # OPERATOR_HANDLE_DOMAIN). nil = unset; partial or invalid config fails startup.
  operator: nil,
  # s-1116: explicit operator-approved federated World ledger (default [] = fail-closed)
  # and explicit public-read blob allowlist (default [] = none).
  federated_worlds: [],
  public_read_blake3s: []

config :ex_aws,
  json_codec: Jason,
  http_client: Assets.CAS.ExAwsReq

config :assets, Assets.Repo,
  database: Path.expand("../priv/assets_dev.sqlite3", Path.dirname(__ENV__.file)),
  pool_size: 5,
  stacktrace: true,
  show_sensitive_data_on_connection_error: true,
  busy_timeout: 5_000

config :assets, AssetsWeb.Endpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [json: AssetsWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: Assets.PubSub,
  live_view: [signing_salt: "assets-slice-c"]

# x00d9: heavy write paths (IP × auth_sub). Override in runtime.exs via env.
config :assets, Assets.RateLimit,
  enabled: true,
  limits: %{
    blob_put: %{
      ip: %{limit: 30, period_ms: 60_000},
      user: %{limit: 15, period_ms: 60_000}
    },
    vcs_push: %{
      ip: %{limit: 20, period_ms: 60_000},
      user: %{limit: 10, period_ms: 60_000}
    },
    vcs_negotiate: %{
      ip: %{limit: 60, period_ms: 60_000},
      user: %{limit: 30, period_ms: 60_000}
    },
    spawn_ticket: %{
      ip: %{limit: 60, period_ms: 60_000},
      user: %{limit: 30, period_ms: 60_000}
    },
    # s-1155: account equipped_avatar GET/PUT/DELETE (IP × auth_sub).
    profile_equipped_avatar: %{
      ip: %{limit: 60, period_ms: 60_000},
      user: %{limit: 30, period_ms: 60_000}
    },
    # s-966: unauthenticated pre-connect operator metadata (IP only).
    operator_info: %{
      ip: %{limit: 60, period_ms: 60_000}
    },
    # s-1116: unauthenticated/federated external blob read (IP only; authenticated reads bypass).
    blob_get_unauth: %{
      ip: %{limit: 120, period_ms: 60_000}
    }
  }

config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id]

config :phoenix, :json_library, Jason

import_config "#{config_env()}.exs"
