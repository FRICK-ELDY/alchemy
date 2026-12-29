import Config

config :assets, Assets.Repo,
  database: Path.expand("../priv/assets_test.sqlite3", Path.dirname(__ENV__.file)),
  pool: Ecto.Adapters.SQL.Sandbox,
  # One connection, so that a test waits in the pool until the previous test has rolled back (#1198).
  # `Sandbox.stop_owner/1` returns before the rollback. On a second connection, a write could then
  # meet the lock that the previous test still holds.
  pool_size: 1,
  # Waits for a lock only when a transaction starts with a write. After a read in the same
  # transaction, SQLite skips the busy handler and fails at once, so this does not replace
  # `pool_size: 1`.
  busy_timeout: 5_000

config :assets, AssetsWeb.Endpoint,
  http: [ip: {127, 0, 0, 1}, port: 4006],
  secret_key_base: "test-only-assets-secret-key-base-slice-c-xxxxxxxxxxxxxxxx",
  server: false

config :assets,
  cas_backend: :local,
  # Boot mkdir only (SSoT for Application env). CAS suites use `cas: true` (x0086).
  # Keep in sync with Assets.CasTmp.boot_cas_path/0 (assertion mirror).
  cas_path: "priv/cas_test",
  quota_limit_bytes: 1024,
  # x0086: do not start reaper/GC GenServers in test (run_now remains for unit tests).
  quota_reserved_reaper_start: false,
  orphan_cas_gc_start: false,
  # Long defaults if a suite starts the GenServer manually; short TTL/grace via put_env.
  quota_reservation_ttl_seconds: 3_600,
  quota_reserved_reaper_interval_ms: 86_400_000,
  orphan_cas_grace_seconds: 3_600,
  orphan_cas_gc_interval_ms: 86_400_000,
  orphan_cas_gc_enabled: true,
  orphan_cas_gc_max_per_run: 100,
  auth_jwks_url: "http://127.0.0.1:9/.well-known/jwks.json",
  auth_jwks_fetch_on_start: false,
  world_jwks_url: "http://127.0.0.1:9/.well-known/jwks.json",
  world_jwks_fetch_on_start: false,
  world_base_url: nil,
  cert_signing_private_key_path: "priv/test_origin_cert_private.pem",
  cert_signing_generate_key_on_startup: true,
  spawn_ticket_private_key_path: "priv/test_spawn_ticket_private.pem",
  spawn_ticket_generate_key_on_startup: true,
  spawn_ticket_ttl_seconds: 60,
  spawn_ticket_max_blake3s: 32,
  max_upload_bytes: 10_000,
  # x008d / x00c9: small pools so ExUnit exercises multi-Port without many OS procs
  blake3_hash_partitions: 2,
  vcs_object_partitions: 2

# x00d9: high ceilings so ordinary controller suites do not trip RL.
config :assets, Assets.RateLimit,
  enabled: true,
  limits: %{
    blob_put: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    vcs_push: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    vcs_negotiate: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    spawn_ticket: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    profile_equipped_avatar: %{
      ip: %{limit: 10_000, period_ms: 60_000},
      user: %{limit: 10_000, period_ms: 60_000}
    },
    operator_info: %{
      ip: %{limit: 10_000, period_ms: 60_000}
    },
    blob_get_unauth: %{
      ip: %{limit: 10_000, period_ms: 60_000}
    }
  }

config :logger, level: :warning
config :phoenix, :plug_init_mode, :runtime
