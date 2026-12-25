import Config

if System.get_env("PHX_SERVER") do
  config :world, WorldWeb.Endpoint, server: true
end

port = String.to_integer(System.get_env("PORT", "4003"))

config :world, WorldWeb.Endpoint, http: [port: port]

if key_path = System.get_env("ROOM_TOKEN_PRIVATE_KEY_PATH") do
  config :world, room_token_private_key_path: key_path
end

# x007e: periodic room_key rotate (hours). 0 disables.
case System.get_env("ROOM_KEY_ROTATE_HOURS") do
  nil ->
    :ok

  raw ->
    case Integer.parse(String.trim(raw)) do
      {hours, ""} when hours >= 0 ->
        config :world, room_key_rotate_hours: hours

      _ ->
        :ok
    end
end

# x0080: HostLeaseSweeper interval (ms). 0 disables periodic sweep.
case System.get_env("HOST_LEASE_SWEEP_MS") do
  nil ->
    :ok

  raw ->
    case Integer.parse(String.trim(raw)) do
      {ms, ""} when ms >= 0 ->
        config :world, host_lease_sweep_ms: ms

      _ ->
        :ok
    end
end

if System.get_env("ROOM_TOKEN_GENERATE_KEY") in ~w(true 1) do
  config :world, room_token_generate_key_on_startup: true
end

# x0167: absolute path to client/web-guest/static/public (Compose volume or release).
case System.get_env("WEB_GUEST_STATIC_DIR") do
  nil ->
    :ok

  raw ->
    trimmed = String.trim(raw)

    if trimmed != "" do
      config :world, web_guest_static_dir: trimmed
    end
end

# Issue #692: opt in only in Mix dev; the destination is fixed in the plug.
config :world,
  dev_guest_login: config_env() == :dev and System.get_env("WORLD_DEV_GUEST_LOGIN") == "true"

# x0155: WebTransport Gateway URI (`aud` / `wt_endpoint`). test ignores shell leftovers.
# Track TTL/renewable locally — `config/2` is applied after this file, so Application.get_env
# would still see compile-time defaults mid-file.
if config_env() != :test do
  case System.get_env("WORLD_WT_ENDPOINT") do
    nil ->
      :ok

    raw ->
      trimmed = String.trim(raw)

      if trimmed != "" do
        config :world, wt_endpoint: trimmed
      end
  end

  # x015c: world → Gateway internal revoke base URL (HTTP control plane; not WT aud).
  case System.get_env("WORLD_WT_GATEWAY_INTERNAL_URL") do
    nil ->
      :ok

    raw ->
      trimmed = String.trim(raw)

      if trimmed != "" do
        config :world, wt_gateway_internal_url: trimmed
      end
  end

  case System.get_env("WORLD_WT_GATEWAY_INTERNAL_TOKEN") do
    nil ->
      :ok

    raw ->
      trimmed = String.trim(raw)

      if trimmed != "" do
        config :world, wt_gateway_internal_token: trimmed
      end
  end

  wt_ttl =
    case System.get_env("WORLD_WT_TICKET_TTL_SECONDS") do
      blank when blank in [nil, ""] ->
        Application.get_env(:world, :wt_ticket_ttl_seconds, 300)

      raw ->
        case Integer.parse(String.trim(raw)) do
          {sec, ""} when sec > 0 ->
            config :world, wt_ticket_ttl_seconds: sec
            sec

          _ ->
            raise "WORLD_WT_TICKET_TTL_SECONDS must be an integer >= 1 (got: #{inspect(raw)})"
        end
    end

  wt_renewable =
    case System.get_env("WORLD_WT_TICKET_RENEWABLE_SECONDS") do
      blank when blank in [nil, ""] ->
        Application.get_env(:world, :wt_ticket_renewable_seconds, 28_800)

      raw ->
        case Integer.parse(String.trim(raw)) do
          {sec, ""} when sec > 0 ->
            config :world, wt_ticket_renewable_seconds: sec
            sec

          _ ->
            raise "WORLD_WT_TICKET_RENEWABLE_SECONDS must be an integer >= 1 (got: #{inspect(raw)})"
        end
    end

  # Fail loud at boot if lease ceiling is not strictly after ticket exp window (D12 / x0155).
  if is_integer(wt_ttl) and is_integer(wt_renewable) and wt_renewable <= wt_ttl do
    raise "WORLD_WT_TICKET_RENEWABLE_SECONDS (#{wt_renewable}) must be > WORLD_WT_TICKET_TTL_SECONDS (#{wt_ttl})"
  end
end

# Explicit true enables anon escape hatch; otherwise keep config default (false).
if System.get_env("WORLD_ALLOW_ANON_TOKENS") in ~w(true 1) do
  config :world, allow_anon_tokens: true
end

if System.get_env("WORLD_ALLOW_ANON_TOKENS") in ~w(false 0) do
  config :world, allow_anon_tokens: false
end

if url = System.get_env("AUTH_JWKS_URL") do
  config :world, auth_jwks_url: url
end

# x00b5 SpawnTicket verification against assets JWKS.
# test では compose / シェルの ASSETS_JWKS_* を無視（WORLD_DATABASE_PATH と同型・#357）。
# Explicit ASSETS_JWKS_URL enables boot-time fetch by default so a wrong host fails loudly.
# Opt out with ASSETS_JWKS_FETCH_ON_START=false; force with =true even when URL is unset (dev default).
if config_env() != :test do
  case System.get_env("ASSETS_JWKS_URL") do
    url when is_binary(url) ->
      trimmed = String.trim(url)

      if trimmed != "" do
        config :world, assets_jwks_url: trimmed

        case System.get_env("ASSETS_JWKS_FETCH_ON_START") do
          v when v in ~w(false 0) ->
            config :world, assets_jwks_fetch_on_start: false

          _ ->
            config :world, assets_jwks_fetch_on_start: true
        end
      else
        if System.get_env("ASSETS_JWKS_FETCH_ON_START") in ~w(true 1) do
          config :world, assets_jwks_fetch_on_start: true
        end
      end

    _ ->
      if System.get_env("ASSETS_JWKS_FETCH_ON_START") in ~w(true 1) do
        config :world, assets_jwks_fetch_on_start: true
      end
  end

  if iss = System.get_env("ASSETS_JWT_ISSUER") do
    trimmed = String.trim(iss)

    if trimmed != "" do
      config :world, assets_jwt_issuer: trimmed
    end
  end
end

# x0066: client CA for ephemeral mTLS (PEM inline or file paths). Never log these.
if pem = System.get_env("MTLS_CA_CERT_PEM") do
  config :world, mtls_ca_cert_pem: pem
end

if pem = System.get_env("MTLS_CA_KEY_PEM") do
  config :world, mtls_ca_key_pem: pem
end

if path = System.get_env("MTLS_CA_CERT_PATH") do
  config :world, mtls_ca_cert_path: path
end

if path = System.get_env("MTLS_CA_KEY_PATH") do
  config :world, mtls_ca_key_path: path
end

if url = System.get_env("AUTH_INTERNAL_URL") do
  config :world, auth_internal_url: url
end

# s-1070: allow independent dev sites to override the dev-internal-token default
# so world ↔ auth S2S credentials stay isolated per site. `:test` keeps test.exs;
# `:prod` requires AUTH_INTERNAL_TOKEN below.
if config_env() == :dev do
  case System.get_env("AUTH_INTERNAL_TOKEN") do
    token when is_binary(token) ->
      trimmed = String.trim(token)
      if trimmed != "", do: config(:world, auth_internal_token: trimmed)

    _ ->
      :ok
  end
end

if proxies = System.get_env("TRUSTED_PROXIES") do
  list =
    proxies
    |> String.split(",", trim: true)
    |> Enum.map(&String.trim/1)
    |> Enum.reject(&(&1 == ""))

  config :world, trusted_proxies: list
end

if issuer = System.get_env("AUTH_JWT_ISSUER") do
  config :world, auth_jwt_issuer: issuer
end

if audience = System.get_env("AUTH_JWT_AUDIENCE") do
  config :world, auth_jwt_audience: audience
end

# x014a: required Terms version. Unset / empty keeps the built-in version; a whitespace-only or
# over-long value is rejected at boot (it would otherwise lock every user out via the
# fail-closed gate). Not read in :test so a shell leftover cannot change ExUnit expectations.
if config_env() != :test do
  # Empty = unset (compose passes `${WORLD_REQUIRED_TOS_VERSION:-}`), keeping the built-in version.
  case System.get_env("WORLD_REQUIRED_TOS_VERSION", "") do
    "" ->
      :ok

    raw ->
      version = String.trim(raw)

      if version == "" or byte_size(version) > 64 do
        raise "WORLD_REQUIRED_TOS_VERSION must be a non-empty string (<= 64 bytes)."
      end

      config :world, required_tos_version: version
  end
end

# s-966: optional self-declared operator identity (fail-fast validated in World.Application.start/2).
# `:test` ignores the shell so ExUnit expectations stay pinned to config.exs.
if config_env() != :test do
  operator_env = %{
    operator_id: System.get_env("OPERATOR_ID"),
    display_name: System.get_env("OPERATOR_DISPLAY_NAME"),
    handle_domain: System.get_env("OPERATOR_HANDLE_DOMAIN")
  }

  if Enum.any?(operator_env, fn {_k, v} -> not is_nil(v) and v != "" end) do
    config :world, :operator, operator_env
  end

  # s-1115: Exhibit Federation runtime config (test ignores shell env).
  if config_env() == :dev and
       System.get_env("WORLD_FEDERATION_ALLOW_LOCAL_HTTP") in ~w(true 1) do
    config :world, federation_allow_insecure_local_endpoints: true
  end

  case System.get_env("WORLD_FEDERATION_ENTRY_ENDPOINT") do
    url when is_binary(url) ->
      trimmed = String.trim(url)
      if trimmed != "", do: config(:world, federation_public_entry_endpoint: trimmed)

    _ ->
      :ok
  end

  case System.get_env("WORLD_FEDERATION_FETCH_INTERVAL_MS") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Integer.parse(String.trim(raw)) do
        {ms, ""} when ms >= 0 ->
          config :world, federation_fetch_interval_ms: ms

        _ ->
          raise "WORLD_FEDERATION_FETCH_INTERVAL_MS must be an integer >= 0 (got: #{inspect(raw)})"
      end
  end

  case System.get_env("WORLD_FEDERATION_PEERS_JSON") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Jason.decode(raw) do
        {:ok, list} when is_list(list) ->
          config :world, federation_seed_peers: list

        _ ->
          raise "WORLD_FEDERATION_PEERS_JSON must be a JSON array of peer objects."
      end
  end

  # s-1118: multi-relay config & health monitor intervals (test ignores shell env).
  case System.get_env("DEFAULT_RELAY_ID") do
    val when is_binary(val) ->
      trimmed = String.trim(val)
      if trimmed != "", do: config(:world, default_relay_id: trimmed)

    _ ->
      :ok
  end

  case System.get_env("RELAY_ALLOCATE_URL") do
    val when is_binary(val) ->
      trimmed = String.trim(val)
      if trimmed != "", do: config(:world, default_relay_allocate_url: trimmed)

    _ ->
      :ok
  end

  case System.get_env("RELAY_CONNECT_URL") do
    val when is_binary(val) ->
      trimmed = String.trim(val)
      if trimmed != "", do: config(:world, default_relay_connect_url: trimmed)

    _ ->
      :ok
  end

  case System.get_env("WORLD_RELAYS_JSON") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Jason.decode(raw) do
        {:ok, list} when is_list(list) ->
          config :world, relays: list

        _ ->
          raise "WORLD_RELAYS_JSON must be a JSON array of relay node objects."
      end
  end

  case System.get_env("WORLD_RELAY_HEALTH_INTERVAL_MS") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Integer.parse(String.trim(raw)) do
        {ms, ""} when ms >= 0 ->
          config :world, relay_health_check_interval_ms: ms

        _ ->
          raise "WORLD_RELAY_HEALTH_INTERVAL_MS must be an integer >= 0 (got: #{inspect(raw)})"
      end
  end

  case System.get_env("WORLD_RELAY_HEALTH_TIMEOUT_MS") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Integer.parse(String.trim(raw)) do
        {ms, ""} when ms > 0 ->
          config :world, relay_health_timeout_ms: ms

        _ ->
          raise "WORLD_RELAY_HEALTH_TIMEOUT_MS must be an integer >= 1 (got: #{inspect(raw)})"
      end
  end
end

if bin = System.get_env("MANIFEST_SEAL_HASH_BIN") do
  config :world, manifest_seal_hash_bin: bin
end

# x0153: voice-report intake Port binary + retention. test では env を無視（ExUnit は既定の探索）。
if config_env() != :test do
  if bin = System.get_env("VOICE_REPORT_INTAKE_BIN") do
    config :world, voice_report_intake_bin: bin
  end

  case System.get_env("WORLD_VOICE_REPORT_RETENTION_DAYS") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Integer.parse(String.trim(raw)) do
        {days, ""} when days > 0 ->
          config :world, voice_report_retention_days: days

        _ ->
          raise "WORLD_VOICE_REPORT_RETENTION_DAYS must be an integer >= 1 (got: #{inspect(raw)})"
      end
  end
end

# x008d: partition count at **boot host** (not mix release build host).
# test では env を無視（CI/シェル残留で test.exs の 2 を壊さない）。
if config_env() != :test do
  case System.get_env("MANIFEST_SEAL_HASH_PARTITIONS") do
    nil ->
      config :world, manifest_seal_hash_partitions: System.schedulers_online()

    raw ->
      trimmed = String.trim(raw)

      count =
        case Integer.parse(trimmed) do
          {n, ""} when n >= 1 ->
            n

          _ ->
            raise "MANIFEST_SEAL_HASH_PARTITIONS must be an integer >= 1 (got: #{inspect(raw)})"
        end

      config :world, manifest_seal_hash_partitions: count
  end
end

if System.get_env("BIND_ALL") in ~w(true 1) do
  config :world, WorldWeb.Endpoint,
    http: [ip: {0, 0, 0, 0}, port: port],
    server: true
end

# Same env name as host/client (`zenoh-connect`). Default stays config.exs value.
if endpoint = System.get_env("ZENOH_CONNECT") do
  config :world, zenoh_connect: endpoint
end

# x0039/x003b: test uses config/test.exs path; ignore developer WORLD_DATABASE_PATH
# so compose `.env` / day-to-day DB cannot pollute ExUnit (assets CAS isolation と同型).
if config_env() != :test do
  if db_path = System.get_env("WORLD_DATABASE_PATH") do
    config :world, World.Repo, database: db_path
  end
end

if config_env() == :prod do
  secret_key_base =
    System.get_env("SECRET_KEY_BASE") ||
      raise "environment variable SECRET_KEY_BASE is missing."

  database =
    System.get_env("WORLD_DATABASE_PATH") ||
      raise "environment variable WORLD_DATABASE_PATH is missing (SQLite file path)."

  internal_token =
    System.get_env("AUTH_INTERNAL_TOKEN") ||
      raise """
      environment variable AUTH_INTERNAL_TOKEN is missing.
      Required for world → auth S2S (fail-closed; no default secret).
      """

  # #357: never bake loopback :4004 into prod — multi-env would silently trust the wrong assets.
  assets_jwks_url =
    case System.get_env("ASSETS_JWKS_URL") do
      url when is_binary(url) ->
        trimmed = String.trim(url)

        if trimmed != "" do
          trimmed
        else
          raise """
          environment variable ASSETS_JWKS_URL is empty.
          Required for SpawnTicket verification (fail-closed; no prod default to :4004).
          """
        end

      _ ->
        raise """
        environment variable ASSETS_JWKS_URL is missing.
        Required for SpawnTicket verification (fail-closed; no prod default to :4004).
        """
    end

  config :world, WorldWeb.Endpoint,
    http: [ip: {0, 0, 0, 0}, port: port],
    secret_key_base: secret_key_base

  config :world, World.Repo,
    database: database,
    pool_size: String.to_integer(System.get_env("POOL_SIZE") || "5")

  config :world,
    auth_internal_token: internal_token,
    assets_jwks_url: assets_jwks_url,
    assets_jwks_fetch_on_start:
      System.get_env("ASSETS_JWKS_FETCH_ON_START", "true") not in ~w(false 0),
    room_token_generate_key_on_startup:
      System.get_env("ROOM_TOKEN_GENERATE_KEY", "false") in ~w(true 1),
    allow_anon_tokens: System.get_env("WORLD_ALLOW_ANON_TOKENS", "false") in ~w(true 1)

  # x0153: quarantine store for reported voice clips — a **private** R2 bucket, never the public
  # assets CAS. Without WORLD_VOICE_REPORT_R2_ENDPOINT the store fails closed (reports with audio
  # get 503; reports without audio still work). The endpoint must be https, and the operator must
  # explicitly acknowledge that the bucket is private, encrypted at rest and reachable only with
  # least-privilege credentials (WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK) — world cannot verify that.
  voice_report_store_env = fn name ->
    case System.get_env(name) do
      v when is_binary(v) ->
        case String.trim(v) do
          "" -> nil
          trimmed -> trimmed
        end

      _ ->
        nil
    end
  end

  case voice_report_store_env.("WORLD_VOICE_REPORT_R2_ENDPOINT") do
    nil ->
      config :world, voice_report_clip_store: World.Moderation.ClipStore.Unconfigured

    endpoint ->
      unless String.starts_with?(endpoint, "https://") do
        raise "WORLD_VOICE_REPORT_R2_ENDPOINT must be an https:// URL (HTTPS transport is required)."
      end

      unless System.get_env("WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK") in ~w(true 1) do
        raise """
        WORLD_VOICE_REPORT_R2_ENCRYPTION_ACK=true is required when the voice-report R2 store is
        configured: confirm the bucket is private, encrypted at rest and the credentials are
        least-privilege (world cannot verify this).
        """
      end

      required = fn name ->
        voice_report_store_env.(name) || raise "environment variable #{name} is missing."
      end

      config :world,
        voice_report_clip_store: World.Moderation.ClipStore.R2,
        voice_report_r2: [
          endpoint: endpoint,
          bucket: required.("WORLD_VOICE_REPORT_R2_BUCKET"),
          access_key_id: required.("WORLD_VOICE_REPORT_R2_ACCESS_KEY_ID"),
          secret_access_key: required.("WORLD_VOICE_REPORT_R2_SECRET_ACCESS_KEY"),
          region: voice_report_store_env.("WORLD_VOICE_REPORT_R2_REGION") || "auto"
        ]
  end

  if max_rooms = System.get_env("WORLD_MAX_ROOMS_PER_OWNER") do
    config :world, max_rooms_per_owner: String.to_integer(max_rooms)
  end
end

# Rate limits: prod always applies (env or baked defaults). Compose `MIX_ENV=dev` applies
# only when WORLD_RATE_LIMIT_* is present (x0154 Phase 2c load overlay) so config/dev.exs
# long windows stay intact for ordinary e2e / local DX. Test keeps config/test.exs only.
rate_limit_env_present? =
  System.get_env()
  |> Enum.any?(fn {k, _} -> String.starts_with?(k, "WORLD_RATE_LIMIT_") end)

if config_env() == :prod or (config_env() != :test and rate_limit_env_present?) do
  rate_limit_env_integer = fn name, default ->
    case System.get_env(name) do
      nil -> default
      value -> String.to_integer(value)
    end
  end

  # x010f: long + optional short (burst) for token / catalog.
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

  config :world, World.RateLimit,
    limits: %{
      room_create: %{
        ip: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_CREATE_IP_LIMIT", 30),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_CREATE_IP_PERIOD_MS", 60_000)
        },
        user: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_CREATE_USER_LIMIT", 10),
          period_ms:
            rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_CREATE_USER_PERIOD_MS", 60_000)
        }
      },
      room_token: %{
        ip:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_ROOM_TOKEN_IP_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_TOKEN_IP_PERIOD_MS",
            60,
            60_000,
            "WORLD_RATE_LIMIT_ROOM_TOKEN_IP_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_TOKEN_IP_SHORT_PERIOD_MS",
            15,
            10_000
          ),
        user:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_ROOM_TOKEN_USER_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_TOKEN_USER_PERIOD_MS",
            30,
            60_000,
            "WORLD_RATE_LIMIT_ROOM_TOKEN_USER_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_TOKEN_USER_SHORT_PERIOD_MS",
            8,
            10_000
          )
      },
      room_visibility: %{
        ip: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_VISIBILITY_IP_LIMIT", 60),
          period_ms:
            rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_VISIBILITY_IP_PERIOD_MS", 60_000)
        },
        user: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_VISIBILITY_USER_LIMIT", 30),
          period_ms:
            rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_VISIBILITY_USER_PERIOD_MS", 60_000)
        }
      },
      # x00d2 / x010f: catalog list/show + short burst floor
      room_catalog: %{
        ip:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_ROOM_CATALOG_IP_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_CATALOG_IP_PERIOD_MS",
            120,
            60_000,
            "WORLD_RATE_LIMIT_ROOM_CATALOG_IP_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_CATALOG_IP_SHORT_PERIOD_MS",
            20,
            10_000
          ),
        user:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_ROOM_CATALOG_USER_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_CATALOG_USER_PERIOD_MS",
            60,
            60_000,
            "WORLD_RATE_LIMIT_ROOM_CATALOG_USER_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_ROOM_CATALOG_USER_SHORT_PERIOD_MS",
            12,
            10_000
          )
      },
      # x00d2: lightweight epoch probe
      room_key_epoch: %{
        ip: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_KEY_EPOCH_IP_LIMIT", 240),
          period_ms:
            rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_KEY_EPOCH_IP_PERIOD_MS", 60_000)
        },
        jti: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_KEY_EPOCH_JTI_LIMIT", 120),
          period_ms:
            rate_limit_env_integer.("WORLD_RATE_LIMIT_ROOM_KEY_EPOCH_JTI_PERIOD_MS", 60_000)
        }
      },
      # x0084: host Room Token / PlaceRead
      host_seal: %{
        ip: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SEAL_IP_LIMIT", 30),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SEAL_IP_PERIOD_MS", 60_000)
        },
        jti: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SEAL_JTI_LIMIT", 15),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SEAL_JTI_PERIOD_MS", 60_000)
        }
      },
      host_scene: %{
        ip: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SCENE_IP_LIMIT", 120),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SCENE_IP_PERIOD_MS", 60_000)
        },
        jti: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SCENE_JTI_LIMIT", 60),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_HOST_SCENE_JTI_PERIOD_MS", 60_000)
        }
      },
      place_read: %{
        ip: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_PLACE_READ_IP_LIMIT", 60),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_PLACE_READ_IP_PERIOD_MS", 60_000)
        },
        jti: %{
          limit: rate_limit_env_integer.("WORLD_RATE_LIMIT_PLACE_READ_JTI_LIMIT", 30),
          period_ms: rate_limit_env_integer.("WORLD_RATE_LIMIT_PLACE_READ_JTI_PERIOD_MS", 60_000)
        }
      },
      # x0153: voice report intake (IP + user, long + short window)
      voice_report: %{
        ip:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_VOICE_REPORT_IP_LIMIT",
            "WORLD_RATE_LIMIT_VOICE_REPORT_IP_PERIOD_MS",
            20,
            60_000,
            "WORLD_RATE_LIMIT_VOICE_REPORT_IP_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_VOICE_REPORT_IP_SHORT_PERIOD_MS",
            5,
            10_000
          ),
        user:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_VOICE_REPORT_USER_LIMIT",
            "WORLD_RATE_LIMIT_VOICE_REPORT_USER_PERIOD_MS",
            10,
            60_000,
            "WORLD_RATE_LIMIT_VOICE_REPORT_USER_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_VOICE_REPORT_USER_SHORT_PERIOD_MS",
            3,
            10_000
          )
      },
      # s-966: unauthenticated pre-connect operator metadata (IP only)
      operator_info: %{
        ip:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_OPERATOR_INFO_IP_LIMIT",
            "WORLD_RATE_LIMIT_OPERATOR_INFO_IP_PERIOD_MS",
            60,
            60_000,
            "WORLD_RATE_LIMIT_OPERATOR_INFO_IP_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_OPERATOR_INFO_IP_SHORT_PERIOD_MS",
            15,
            10_000
          )
      },
      # s-1115: B-side S2S federated exhibit export (IP only)
      federation_export: %{
        ip:
          rate_limit_axis.(
            "WORLD_RATE_LIMIT_FEDERATION_EXPORT_IP_LIMIT",
            "WORLD_RATE_LIMIT_FEDERATION_EXPORT_IP_PERIOD_MS",
            60,
            60_000,
            "WORLD_RATE_LIMIT_FEDERATION_EXPORT_IP_SHORT_LIMIT",
            "WORLD_RATE_LIMIT_FEDERATION_EXPORT_IP_SHORT_PERIOD_MS",
            15,
            10_000
          )
      }
    }
end
