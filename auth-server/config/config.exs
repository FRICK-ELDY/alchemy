# This file is responsible for configuring your application
# and its dependencies with the aid of the Config module.
#
# This configuration file is loaded before any dependency and
# is restricted to this project.

# General application configuration
import Config

# Ash 3.37+: string length counting for constraints / validations (x002d).
config :ash, default_string_length_count: :codepoints

config :auth,
  ecto_repos: [Auth.Repo],
  ash_domains: [Auth.Domain],
  generators: [timestamp_type: :utc_datetime],
  jwt_issuer: "alchemy-auth",
  jwt_audience: "alchemy-platform",
  jwt_ttl_seconds: 900,
  jwt_private_key_path: "priv/jwt_private.pem",
  jwt_verification_key_paths: [],
  jwt_generate_key_on_startup: true,
  refresh_token_inactivity_days: 7,
  refresh_token_reuse_grace_seconds: 10,
  refresh_token_gc_grace_days: 7,
  token_cleanup_interval_ms: 3_600_000,
  # x014a: `tos_url` is the **version-fixed** URL of exactly `tos_version` (change both together;
  # prod: TOS_VERSION + TOS_URL). world-server `required_tos_version` must follow, auth first.
  tos_version: "2026-07-03",
  tos_url: "https://alchemy.frick-eldy.com/terms/2026-07-03",
  privacy_policy_url: "https://alchemy.frick-eldy.com/privacy",
  auth_frontend_url: "http://localhost:4000",
  email_verification_token_ttl_hours: 24,
  password_reset_token_ttl_hours: 1,
  mail_from: {"Alchemy Auth", "noreply@alchemy.frick-eldy.com"},
  # Lifecycle emails: async via Auth.TaskSupervisor so register/reset APIs
  # do not wait on SMTP/HTTP (issue #452). Overridden to false in test.
  mail_async: true,
  # x0167: exact Origin allowlist for browser Guest (AUTH_CORS_ORIGINS). [] = CORS off.
  cors_origins: [],
  # s-963: optional self-declared operator identity (OPERATOR_ID / OPERATOR_DISPLAY_NAME /
  # OPERATOR_HANDLE_DOMAIN). nil = unset; partial or invalid config fails startup.
  operator: nil

# internal_token: set in dev/test only; prod requires AUTH_INTERNAL_TOKEN (runtime.exs).
config :auth, :trusted_proxies, []

# x010f: credential routes carry optional `:short` (10s floor) under each axis.
# Long windows stay capacity planning; short windows catch sub-second bursts (#363).
config :auth, Auth.RateLimit,
  enabled: true,
  limits: %{
    login: %{
      ip: %{limit: 30, period_ms: 60_000, short: %{limit: 8, period_ms: 10_000}},
      identifier: %{limit: 10, period_ms: 60_000, short: %{limit: 3, period_ms: 10_000}}
    },
    register: %{
      ip: %{limit: 10, period_ms: 3_600_000, short: %{limit: 5, period_ms: 10_000}},
      email: %{limit: 5, period_ms: 3_600_000, short: %{limit: 2, period_ms: 10_000}}
    },
    refresh: %{
      ip: %{limit: 60, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}},
      token: %{limit: 20, period_ms: 60_000, short: %{limit: 5, period_ms: 10_000}}
    },
    resend_verification: %{
      ip: %{limit: 10, period_ms: 3_600_000, short: %{limit: 5, period_ms: 10_000}},
      email: %{limit: 5, period_ms: 3_600_000, short: %{limit: 2, period_ms: 10_000}}
    },
    forgot_password: %{
      ip: %{limit: 10, period_ms: 3_600_000, short: %{limit: 5, period_ms: 10_000}},
      email: %{limit: 5, period_ms: 3_600_000, short: %{limit: 2, period_ms: 10_000}}
    },
    reset_password: %{
      ip: %{limit: 20, period_ms: 3_600_000, short: %{limit: 8, period_ms: 10_000}}
    },
    verify_email: %{
      ip: %{limit: 30, period_ms: 3_600_000, short: %{limit: 10, period_ms: 10_000}}
    },
    operator_info: %{
      ip: %{limit: 60, period_ms: 60_000, short: %{limit: 15, period_ms: 10_000}}
    },
    social_mutate: %{
      ip: %{limit: 60, period_ms: 60_000},
      user: %{limit: 30, period_ms: 60_000}
    },
    social_read: %{
      ip: %{limit: 180, period_ms: 60_000, short: %{limit: 45, period_ms: 10_000}},
      user: %{limit: 90, period_ms: 60_000, short: %{limit: 20, period_ms: 10_000}}
    }
  }

# Configure the endpoint
config :auth, AuthWeb.Endpoint,
  url: [host: "localhost"],
  adapter: Bandit.PhoenixAdapter,
  render_errors: [
    formats: [json: AuthWeb.ErrorJSON],
    layout: false
  ],
  pubsub_server: Auth.PubSub,
  live_view: [signing_salt: "PiklzKln"]

# Configure the mailer
#
# By default it uses the "Local" adapter which stores the emails
# locally. You can see the emails in your browser, at "/dev/mailbox".
#
# For production it's recommended to configure a different adapter
# at the `config/runtime.exs`.
config :auth, Auth.Mailer, adapter: Swoosh.Adapters.Local

# Configure Elixir's Logger
config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:request_id, :access_jti]

# Use Jason for JSON parsing in Phoenix
config :phoenix, :json_library, Jason

# Import environment specific config. This must remain at the bottom
# of this file so it overrides the configuration defined above.
import_config "#{config_env()}.exs"
