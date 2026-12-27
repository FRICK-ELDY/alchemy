import Config

config :world, World.Repo,
  database:
    Path.expand(
      "../priv/data/world_test#{System.get_env("MIX_TEST_PARTITION")}.db",
      __DIR__
    ),
  pool: Ecto.Adapters.SQL.Sandbox,
  # One connection, so that a test waits in the pool until the previous test has rolled back (#1196).
  # `Sandbox.stop_owner/1` returns before the rollback. On a second connection, a write could then
  # meet the lock that the previous test still holds.
  pool_size: 1,
  # Waits for a lock only when a transaction starts with a write. After a read in the same
  # transaction, SQLite skips the busy handler and fails at once, so this does not replace
  # `pool_size: 1`.
  busy_timeout: 10_000

config :world, WorldWeb.Endpoint,
  http: [ip: {127, 0, 0, 1}, port: 4005],
  secret_key_base: "test-only-world-secret-key-base-slice-b-xxxxxxxxxxxxxxxx",
  server: false

config :world,
  room_token_private_key_path: "priv/test_room_jwt_private.pem",
  room_token_generate_key_on_startup: true,
  allow_anon_tokens: false,
  auth_jwks_url: "http://127.0.0.1:9/.well-known/jwks.json",
  # Tests install JWKS via World.Auth.Jwks.install_test_jwks!/2.
  auth_jwks_fetch_on_start: false,
  assets_jwks_url: "http://127.0.0.1:9/.well-known/jwks.json",
  # Tests install JWKS via World.Assets.Jwks.install_test_jwks!/2.
  assets_jwks_fetch_on_start: false,
  assets_jwt_issuer: "alchemy-assets",
  auth_access_mode: :stub,
  auth_access_stub: fn _owner, _viewer, _vis -> false end,
  auth_internal_token: "dev-internal-token",
  # x015c: Gateway revoke notify is stubbed in ExUnit (no live Gateway HTTP).
  gateway_notify_mode: :stub,
  wt_gateway_internal_url: "http://127.0.0.1:7451",
  trusted_proxies: [],
  # No NIF session / zenohd in ExUnit — in-memory adapter only.
  zenoh_adapter: World.Network.Zenoh.LocalStubAdapter,
  # High enough that multi-room tests do not hit the structural cap.
  max_rooms_per_owner: 10_000,
  # x008d: small pool so ExUnit exercises multi-Port without spawning many OS procs
  manifest_seal_hash_partitions: 2,
  # Disable periodic lease sweep in ExUnit (direct `expire_due_host_leases/0` coverage).
  # In shared Sandbox mode a sweep would run on the test's own connection and change its rows.
  host_lease_sweep_ms: 0,
  # x014c: no background purge in ExUnit (same Sandbox reasoning as the lease sweep).
  connection_audit_purge_ms: 0,
  # x0153: no background sweep in ExUnit; isolated clip dir (never the dev dir).
  voice_report_purge_ms: 0,
  # s-1115: no background federation fetch timer in ExUnit (tests invoke Fetcher directly).
  federation_fetch_interval_ms: 0,
  federation_allow_insecure_local_endpoints: false,
  federation_seed_peers: [],
  # s-1118: no background relay health timer in ExUnit (tests invoke HealthMonitor directly).
  relays: nil,
  relay_health_check_interval_ms: 0,
  relay_health_timeout_ms: 2_000,
  voice_report_clip_dir:
    Path.expand(
      "../priv/data/test_voice_report_clips#{System.get_env("MIX_TEST_PARTITION")}",
      __DIR__
    )

config :world, World.RateLimit,
  limits: %{
    room_create: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    room_token: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    room_visibility: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    room_catalog: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    room_key_epoch: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      jti: %{limit: 10_000, period_ms: 60_000}
    },
    host_seal: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      jti: %{limit: 10_000, period_ms: 60_000}
    },
    host_scene: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      jti: %{limit: 10_000, period_ms: 60_000}
    },
    place_read: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      jti: %{limit: 10_000, period_ms: 60_000}
    },
    voice_report: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    operator_info: %{
      ip: %{limit: 10_000, period_ms: 60_000}
    },
    federation_export: %{
      ip: %{limit: 10_000, period_ms: 60_000}
    }
  }

config :logger, level: :warning
config :phoenix, :plug_init_mode, :runtime
