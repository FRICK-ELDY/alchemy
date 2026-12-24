import Config

config :world, auth_internal_token: "dev-internal-token"
config :world, max_rooms_per_owner: 100

# Long windows stay loose for local/e2e DX; short floors match prod (x010f / #363).
config :world, World.RateLimit,
  limits: %{
    room_create: %{
      ip: %{limit: 300, period_ms: 60_000},
      user: %{limit: 300, period_ms: 60_000}
    },
    room_token: %{
      ip: %{limit: 300, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}},
      user: %{limit: 300, period_ms: 60_000, short: %{limit: 8, period_ms: 10_000}}
    },
    room_visibility: %{
      ip: %{limit: 300, period_ms: 60_000},
      user: %{limit: 300, period_ms: 60_000}
    },
    room_catalog: %{
      ip: %{limit: 300, period_ms: 60_000, short: %{limit: 20, period_ms: 10_000}},
      user: %{limit: 300, period_ms: 60_000, short: %{limit: 12, period_ms: 10_000}}
    },
    room_key_epoch: %{
      ip: %{limit: 300, period_ms: 60_000},
      jti: %{limit: 300, period_ms: 60_000}
    },
    host_seal: %{
      ip: %{limit: 300, period_ms: 60_000},
      jti: %{limit: 300, period_ms: 60_000}
    },
    host_scene: %{
      ip: %{limit: 300, period_ms: 60_000},
      jti: %{limit: 300, period_ms: 60_000}
    },
    place_read: %{
      ip: %{limit: 300, period_ms: 60_000},
      jti: %{limit: 300, period_ms: 60_000}
    },
    voice_report: %{
      ip: %{limit: 300, period_ms: 60_000, short: %{limit: 5, period_ms: 10_000}},
      user: %{limit: 300, period_ms: 60_000, short: %{limit: 3, period_ms: 10_000}}
    },
    operator_info: %{
      ip: %{limit: 300, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}}
    },
    federation_export: %{
      ip: %{limit: 300, period_ms: 60_000, short: %{limit: 30, period_ms: 10_000}}
    }
  }

config :world, World.Repo,
  database: Path.expand("../priv/data/world_dev.db", __DIR__),
  pool_size: 5,
  show_sensitive_data_on_connection_error: true

config :world, WorldWeb.Endpoint,
  http: [ip: {127, 0, 0, 1}, port: 4003],
  check_origin: false,
  code_reloader: true,
  debug_errors: true,
  secret_key_base: "dev-only-world-secret-key-base-slice-b-change-in-prod-32b+",
  watchers: []

config :logger, :default_handler, level: :debug

config :phoenix, :stacktrace_depth, 20
config :phoenix, :plug_init_mode, :runtime
