import Config

database_ssl? = System.get_env("DATABASE_SSL") in ~w(true 1)
database_ssl_ca = System.get_env("DATABASE_SSL_CA_CERT")

repo_ssl_verify_opts = [
  verify: :verify_peer,
  customize_hostname_check: [
    match_fun: :public_key.pkix_verify_hostname_match_fun(:https)
  ]
]

repo_ssl =
  cond do
    database_ssl? && is_binary(database_ssl_ca) && database_ssl_ca != "" ->
      [ssl: [cacertfile: database_ssl_ca] ++ repo_ssl_verify_opts]

    database_ssl? ->
      [ssl: true]

    true ->
      []
  end

# config/runtime.exs is executed for all environments, including
# during releases. It is executed after compilation and before the
# system starts, so it is typically used to load production configuration
# and secrets from environment variables or elsewhere. Do not define
# any compile-time configuration in here, as it won't be applied.
# The block below contains prod specific runtime configuration.

# ## Using releases
#
# If you use `mix release`, you need to explicitly enable the server
# by passing the PHX_SERVER=true when you start it:
#
#     PHX_SERVER=true bin/auth start
#
# Alternatively, you can use `mix phx.gen.release` to generate a `bin/server`
# script that automatically sets the env var above.
if System.get_env("PHX_SERVER") do
  config :auth, AuthWeb.Endpoint, server: true
end

# x0167: comma-separated exact Origins (e.g. http://127.0.0.1:4103). Empty = CORS off.
case System.get_env("AUTH_CORS_ORIGINS") do
  nil ->
    :ok

  raw ->
    origins =
      raw
      |> String.split(",", trim: true)
      |> Enum.map(&String.trim/1)
      |> Enum.reject(&(&1 == ""))

    config :auth, cors_origins: origins
end

# Non-prod: optional override of config/*.exs defaults. Prod: required below.
if config_env() != :prod do
  if token = System.get_env("AUTH_INTERNAL_TOKEN") do
    config :auth, :internal_token, token
  end
end

# Dev-only: optional WORLD_INTERNAL_URL override (keep :test on test.exs sink).
# Blank / whitespace-only values are ignored so they do not wipe the :4003 default.
if config_env() == :dev do
  url = System.get_env("WORLD_INTERNAL_URL", "") |> String.trim()

  if url != "" do
    config :auth, :world_internal_url, url
  end
end

# x014a / x0154 Phase 2b: publish a Terms version without a rebuild in **non-test** envs
# (dev Compose E2E included). Same unit rules as the `:prod` block below — set both or neither.
# `:test` ignores the shell so ExUnit expectations stay pinned to config.exs.
# Publish order: auth first, then world `WORLD_REQUIRED_TOS_VERSION`.
if config_env() != :test do
  case {System.get_env("TOS_VERSION", ""), System.get_env("TOS_URL", "")} do
    {"", ""} ->
      :ok

    {version, url} when version == "" or url == "" ->
      raise "TOS_VERSION and TOS_URL must be set together (version-fixed Terms URL)."

    {version, url} ->
      version = String.trim(version)
      url = String.trim(url)

      if version == "" or byte_size(version) > 64 or not String.starts_with?(url, "https://") or
           not String.contains?(url, version) do
        raise """
        TOS_VERSION must be a non-empty string (<= 64 bytes) and TOS_URL an https:// URL
        pointing at that exact version of the Terms (the URL must contain the version string).
        """
      end

      config :auth, tos_version: version, tos_url: url
  end
end

# s-963: optional self-declared operator identity (fail-fast validated in Auth.Application.start/2).
# `:test` ignores the shell so ExUnit expectations stay pinned to config.exs.
if config_env() != :test do
  operator_env = %{
    operator_id: System.get_env("OPERATOR_ID"),
    display_name: System.get_env("OPERATOR_DISPLAY_NAME"),
    handle_domain: System.get_env("OPERATOR_HANDLE_DOMAIN")
  }

  if Enum.any?(operator_env, fn {_k, v} -> not is_nil(v) and v != "" end) do
    config :auth, :operator, operator_env
  end
end

config :auth, AuthWeb.Endpoint, http: [port: String.to_integer(System.get_env("PORT", "4002"))]

if config_env() != :test and System.get_env("DATABASE_URL") do
  maybe_ipv6 = if System.get_env("ECTO_IPV6") in ~w(true 1), do: [:inet6], else: []

  config :auth,
         Auth.Repo,
         Keyword.merge(
           [
             url: System.get_env("DATABASE_URL"),
             pool_size: String.to_integer(System.get_env("POOL_SIZE") || "10"),
             socket_options: maybe_ipv6
           ],
           repo_ssl
         )
end

# Issue #692: isolate the dev Auth signer from keys copied into the image and
# keep submitted login values out of the dev route/SQL parameter logs.
if config_env() == :dev and System.get_env("AUTH_DEV_GUEST_ROOM") == "true" do
  config :auth, jwt_private_key_path: "/var/lib/alchemy/jwt_private.pem"
  config :auth, Auth.Repo, log: false
  config :phoenix, :filter_parameters, ~w(identifier password token secret)
end

# s-1070: allow independent dev sites (e.g. federation lab) to isolate signer key
# and JWT claims without depending on AUTH_DEV_GUEST_ROOM. `:test` stays pinned to
# test.exs; `:prod` keeps its own strict block below.
if config_env() == :dev do
  case System.get_env("JWT_PRIVATE_KEY_PATH") do
    path when is_binary(path) ->
      trimmed = String.trim(path)
      if trimmed != "", do: config(:auth, :jwt_private_key_path, trimmed)

    _ ->
      :ok
  end

  case System.get_env("JWT_ISSUER") do
    issuer when is_binary(issuer) ->
      trimmed = String.trim(issuer)
      if trimmed != "", do: config(:auth, :jwt_issuer, trimmed)

    _ ->
      :ok
  end

  case System.get_env("JWT_AUDIENCE") do
    audience when is_binary(audience) ->
      trimmed = String.trim(audience)
      if trimmed != "", do: config(:auth, :jwt_audience, trimmed)

    _ ->
      :ok
  end
end

if config_env() != :test and System.get_env("BIND_ALL") in ~w(true 1) do
  config :auth, AuthWeb.Endpoint,
    http: [
      ip: {0, 0, 0, 0},
      port: String.to_integer(System.get_env("PORT", "4002"))
    ],
    server: true
end

if config_env() == :prod do
  internal_token =
    System.get_env("AUTH_INTERNAL_TOKEN") ||
      raise """
      environment variable AUTH_INTERNAL_TOKEN is missing.
      Required for world → auth S2S (fail-closed; no default secret).
      """

  config :auth, :internal_token, internal_token

  world_internal_url =
    System.get_env("WORLD_INTERNAL_URL") ||
      raise """
      environment variable WORLD_INTERNAL_URL is missing.
      Required for auth → world relation_changed S2S (x00a0; no silent localhost default).
      """

  config :auth,
    world_internal_url: world_internal_url,
    world_notify_mode: :http

  database_url =
    System.get_env("DATABASE_URL") ||
      raise """
      environment variable DATABASE_URL is missing.
      For example: ecto://USER:PASS@HOST/DATABASE
      """

  maybe_ipv6 = if System.get_env("ECTO_IPV6") in ~w(true 1), do: [:inet6], else: []

  config :auth,
         Auth.Repo,
         Keyword.merge(
           [
             url: database_url,
             pool_size: String.to_integer(System.get_env("POOL_SIZE") || "10"),
             # For machines with several cores, consider starting multiple pools of `pool_size`
             # pool_count: 4,
             socket_options: maybe_ipv6
           ],
           repo_ssl
         )

  config :auth,
         :jwt_private_key_path,
         System.get_env("JWT_PRIVATE_KEY_PATH") || "priv/jwt_private.pem"

  jwt_verification_key_paths =
    case System.get_env("JWT_VERIFICATION_KEY_PATHS") do
      nil ->
        []

      "" ->
        []

      value ->
        value
        |> String.split(",", trim: true)
        |> Enum.map(&String.trim/1)
        |> Enum.reject(&(&1 == ""))
    end

  config :auth, :jwt_verification_key_paths, jwt_verification_key_paths

  if issuer = System.get_env("JWT_ISSUER") do
    config :auth, :jwt_issuer, issuer
  end

  if audience = System.get_env("JWT_AUDIENCE") do
    config :auth, :jwt_audience, audience
  end

  config :auth, :jwt_generate_key_on_startup, false

  # x014a: TOS_VERSION / TOS_URL are also read for non-test above (dev Compose + prod).
  # The `:prod` path keeps the same validation; empty keeps the built-in pair from config.exs.

  trusted_proxies =
    case System.get_env("TRUSTED_PROXIES") do
      nil -> []
      "" -> []
      value -> String.split(value, ",", trim: true)
    end

  config :auth, :trusted_proxies, trusted_proxies

  if frontend_url = System.get_env("AUTH_FRONTEND_URL") do
    config :auth, :auth_frontend_url, frontend_url
  end

  config :auth, :configure_mailer_at_startup, true

  # The secret key base is used to sign/encrypt cookies and other secrets.
  # A default value is used in config/dev.exs and config/test.exs but you
  # want to use a different value for prod and you most likely don't want
  # to check this value into version control, so we use an environment
  # variable instead.
  secret_key_base =
    System.get_env("SECRET_KEY_BASE") ||
      raise """
      environment variable SECRET_KEY_BASE is missing.
      You can generate one by calling: mix phx.gen.secret
      """

  host = System.get_env("PHX_HOST") || "example.com"

  config :auth, :dns_cluster_query, System.get_env("DNS_CLUSTER_QUERY")

  config :auth, AuthWeb.Endpoint,
    url: [host: host, port: 443, scheme: "https"],
    http: [
      # Enable IPv6 and bind on all interfaces.
      # Set it to  {0, 0, 0, 0, 0, 0, 0, 1} for local network only access.
      # See the documentation on https://bandit.hexdocs.pm/Bandit.html#t:options/0
      # for details about using IPv6 vs IPv4 and loopback vs public addresses.
      ip: {0, 0, 0, 0, 0, 0, 0, 0}
    ],
    secret_key_base: secret_key_base

  # ## SSL Support
  #
  # To get SSL working, you will need to add the `https` key
  # to your endpoint configuration:
  #
  #     config :auth, AuthWeb.Endpoint,
  #       https: [
  #         ...,
  #         port: 443,
  #         cipher_suite: :strong,
  #         keyfile: System.get_env("SOME_APP_SSL_KEY_PATH"),
  #         certfile: System.get_env("SOME_APP_SSL_CERT_PATH")
  #       ]
  #
  # The `cipher_suite` is set to `:strong` to support only the
  # latest and more secure SSL ciphers. This means old browsers
  # and clients may not be supported. You can set it to
  # `:compatible` for wider support.
  #
  # `:keyfile` and `:certfile` expect an absolute path to the key
  # and cert in disk or a relative path inside priv, for example
  # "priv/ssl/server.key". For all supported SSL configuration
  # options, see https://plug.hexdocs.pm/Plug.SSL.html#configure/1
  #
  # We also recommend setting `force_ssl` in your config/prod.exs,
  # ensuring no data is ever sent via http, always redirecting to https:
  #
  #     config :auth, AuthWeb.Endpoint,
  #       force_ssl: [hsts: true]
  #
  # Check `Plug.SSL` for all available options in `force_ssl`.
end

# Rate limits: prod always applies (env or baked defaults). Compose `MIX_ENV=dev` applies
# only when AUTH_RATE_LIMIT_* is present (x0154 Phase 2c load overlay) so config/dev.exs
# long windows stay intact for ordinary e2e / local DX. Test keeps config/test.exs only.
rate_limit_env_present? =
  System.get_env()
  |> Enum.any?(fn {k, _} -> String.starts_with?(k, "AUTH_RATE_LIMIT_") end)

if config_env() == :prod or (config_env() != :test and rate_limit_env_present?) do
  rate_limit_env_integer = fn name, default ->
    case System.get_env(name) do
      nil -> default
      value -> String.to_integer(value)
    end
  end

  # x010f: long + optional short (burst) windows; short defaults match config.exs.
  rate_limit_axis = fn long_limit_env,
                       long_period_env,
                       long_limit,
                       long_period,
                       short_limit_env,
                       short_period_env,
                       short_limit,
                       short_period ->
    %{
      limit: rate_limit_env_integer.(long_limit_env, long_limit),
      period_ms: rate_limit_env_integer.(long_period_env, long_period),
      short: %{
        limit: rate_limit_env_integer.(short_limit_env, short_limit),
        period_ms: rate_limit_env_integer.(short_period_env, short_period)
      }
    }
  end

  rate_limit_limits = %{
    login: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_LOGIN_IP_LIMIT",
          "AUTH_RATE_LIMIT_LOGIN_IP_PERIOD_MS",
          30,
          60_000,
          "AUTH_RATE_LIMIT_LOGIN_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_LOGIN_IP_SHORT_PERIOD_MS",
          8,
          10_000
        ),
      identifier:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_LOGIN_IDENTIFIER_LIMIT",
          "AUTH_RATE_LIMIT_LOGIN_IDENTIFIER_PERIOD_MS",
          10,
          60_000,
          "AUTH_RATE_LIMIT_LOGIN_IDENTIFIER_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_LOGIN_IDENTIFIER_SHORT_PERIOD_MS",
          3,
          10_000
        )
    },
    register: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_REGISTER_IP_LIMIT",
          "AUTH_RATE_LIMIT_REGISTER_IP_PERIOD_MS",
          10,
          3_600_000,
          "AUTH_RATE_LIMIT_REGISTER_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_REGISTER_IP_SHORT_PERIOD_MS",
          5,
          10_000
        ),
      email:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_REGISTER_EMAIL_LIMIT",
          "AUTH_RATE_LIMIT_REGISTER_EMAIL_PERIOD_MS",
          5,
          3_600_000,
          "AUTH_RATE_LIMIT_REGISTER_EMAIL_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_REGISTER_EMAIL_SHORT_PERIOD_MS",
          2,
          10_000
        )
    },
    refresh: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_REFRESH_IP_LIMIT",
          "AUTH_RATE_LIMIT_REFRESH_IP_PERIOD_MS",
          60,
          60_000,
          "AUTH_RATE_LIMIT_REFRESH_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_REFRESH_IP_SHORT_PERIOD_MS",
          15,
          10_000
        ),
      token:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_REFRESH_TOKEN_LIMIT",
          "AUTH_RATE_LIMIT_REFRESH_TOKEN_PERIOD_MS",
          20,
          60_000,
          "AUTH_RATE_LIMIT_REFRESH_TOKEN_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_REFRESH_TOKEN_SHORT_PERIOD_MS",
          5,
          10_000
        )
    },
    resend_verification: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_IP_LIMIT",
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_IP_PERIOD_MS",
          10,
          3_600_000,
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_IP_SHORT_PERIOD_MS",
          5,
          10_000
        ),
      email:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_EMAIL_LIMIT",
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_EMAIL_PERIOD_MS",
          5,
          3_600_000,
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_EMAIL_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_RESEND_VERIFICATION_EMAIL_SHORT_PERIOD_MS",
          2,
          10_000
        )
    },
    forgot_password: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_IP_LIMIT",
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_IP_PERIOD_MS",
          10,
          3_600_000,
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_IP_SHORT_PERIOD_MS",
          5,
          10_000
        ),
      email:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_EMAIL_LIMIT",
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_EMAIL_PERIOD_MS",
          5,
          3_600_000,
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_EMAIL_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_FORGOT_PASSWORD_EMAIL_SHORT_PERIOD_MS",
          2,
          10_000
        )
    },
    reset_password: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_RESET_PASSWORD_IP_LIMIT",
          "AUTH_RATE_LIMIT_RESET_PASSWORD_IP_PERIOD_MS",
          20,
          3_600_000,
          "AUTH_RATE_LIMIT_RESET_PASSWORD_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_RESET_PASSWORD_IP_SHORT_PERIOD_MS",
          8,
          10_000
        )
    },
    verify_email: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_VERIFY_EMAIL_IP_LIMIT",
          "AUTH_RATE_LIMIT_VERIFY_EMAIL_IP_PERIOD_MS",
          30,
          3_600_000,
          "AUTH_RATE_LIMIT_VERIFY_EMAIL_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_VERIFY_EMAIL_IP_SHORT_PERIOD_MS",
          10,
          10_000
        )
    },
    operator_info: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_OPERATOR_INFO_IP_LIMIT",
          "AUTH_RATE_LIMIT_OPERATOR_INFO_IP_PERIOD_MS",
          60,
          60_000,
          "AUTH_RATE_LIMIT_OPERATOR_INFO_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_OPERATOR_INFO_IP_SHORT_PERIOD_MS",
          15,
          10_000
        )
    },
    social_mutate: %{
      ip: %{
        limit: rate_limit_env_integer.("AUTH_RATE_LIMIT_SOCIAL_MUTATE_IP_LIMIT", 60),
        period_ms: rate_limit_env_integer.("AUTH_RATE_LIMIT_SOCIAL_MUTATE_IP_PERIOD_MS", 60_000)
      },
      user: %{
        limit: rate_limit_env_integer.("AUTH_RATE_LIMIT_SOCIAL_MUTATE_USER_LIMIT", 30),
        period_ms: rate_limit_env_integer.("AUTH_RATE_LIMIT_SOCIAL_MUTATE_USER_PERIOD_MS", 60_000)
      }
    },
    social_read: %{
      ip:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_SOCIAL_READ_IP_LIMIT",
          "AUTH_RATE_LIMIT_SOCIAL_READ_IP_PERIOD_MS",
          180,
          60_000,
          "AUTH_RATE_LIMIT_SOCIAL_READ_IP_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_SOCIAL_READ_IP_SHORT_PERIOD_MS",
          45,
          10_000
        ),
      user:
        rate_limit_axis.(
          "AUTH_RATE_LIMIT_SOCIAL_READ_USER_LIMIT",
          "AUTH_RATE_LIMIT_SOCIAL_READ_USER_PERIOD_MS",
          90,
          60_000,
          "AUTH_RATE_LIMIT_SOCIAL_READ_USER_SHORT_LIMIT",
          "AUTH_RATE_LIMIT_SOCIAL_READ_USER_SHORT_PERIOD_MS",
          20,
          10_000
        )
    }
  }

  config :auth, Auth.RateLimit, limits: rate_limit_limits
end

if config_env() == :dev and System.get_env("SMTP_RELAY_HOST") do
  relay = System.get_env("SMTP_RELAY_HOST")
  port = String.to_integer(System.get_env("SMTP_RELAY_PORT", "1025"))
  tls? = System.get_env("SMTP_TLS") in ~w(true 1)
  ssl? = System.get_env("SMTP_SSL") in ~w(true 1)

  config :auth, Auth.Mailer,
    adapter: Swoosh.Adapters.SMTP,
    relay: relay,
    port: port,
    ssl: ssl?,
    tls: if(tls?, do: :always, else: :never),
    auth: :never,
    # Mailpit / local relay is a host, not a domain — skip MX (#452).
    no_mx_lookups: true,
    timeout: 5_000,
    retries: 1

  config :swoosh, :api_client, false
end
