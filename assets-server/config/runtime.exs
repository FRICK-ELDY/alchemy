import Config

if System.get_env("PHX_SERVER") do
  config :assets, AssetsWeb.Endpoint, server: true
end

port = String.to_integer(System.get_env("PORT", "4004"))
config :assets, AssetsWeb.Endpoint, http: [port: port]

# x001e: test keeps config/test.exs (:local). Do not let developer .env / compose
# override CAS into real R2 during `mix test`.
if config_env() != :test do
  if cas = System.get_env("ASSETS_CAS_PATH") do
    config :assets, cas_path: cas
  end

  cas_backend =
    case String.downcase(System.get_env("ASSETS_CAS_BACKEND", "local")) do
      "local" ->
        :local

      "s3" ->
        :s3

      other ->
        raise "ASSETS_CAS_BACKEND must be local or s3 (got: #{inspect(other)})"
    end

  config :assets, cas_backend: cas_backend

  if cas_backend == :s3 do
    bucket =
      System.get_env("ASSETS_S3_BUCKET") ||
        raise "ASSETS_S3_BUCKET is required when ASSETS_CAS_BACKEND=s3"

    access_key_id =
      System.get_env("ASSETS_S3_ACCESS_KEY_ID") ||
        raise "ASSETS_S3_ACCESS_KEY_ID is required when ASSETS_CAS_BACKEND=s3"

    secret_access_key =
      System.get_env("ASSETS_S3_SECRET_ACCESS_KEY") ||
        raise "ASSETS_S3_SECRET_ACCESS_KEY is required when ASSETS_CAS_BACKEND=s3"

    endpoint =
      System.get_env("ASSETS_S3_ENDPOINT") ||
        raise "ASSETS_S3_ENDPOINT is required when ASSETS_CAS_BACKEND=s3 (e.g. https://<ACCOUNT_ID>.r2.cloudflarestorage.com)"

    host =
      endpoint
      |> URI.parse()
      |> Map.get(:host) ||
        raise "ASSETS_S3_ENDPOINT must include a host (got: #{inspect(endpoint)})"

    prefix = System.get_env("ASSETS_S3_PREFIX", "cas/")
    prefix = if String.ends_with?(prefix, "/") or prefix == "", do: prefix, else: prefix <> "/"

    presign_ttl_seconds =
      System.get_env("ASSETS_S3_PRESIGN_TTL_SECONDS", "300")
      |> String.to_integer()

    config :assets,
      cas_s3: %{
        bucket: bucket,
        host: host,
        access_key_id: access_key_id,
        secret_access_key: secret_access_key,
        region: System.get_env("ASSETS_S3_REGION", "auto"),
        prefix: prefix,
        presign_ttl_seconds: presign_ttl_seconds
      }
  end
end

# x001e: keep test.exs DB / JWKS fixtures; compose injects DATABASE_PATH for the
# long-running assets service and must not win during `mix test`.
if config_env() != :test do
  if db = System.get_env("DATABASE_PATH") do
    config :assets, Assets.Repo, database: db
  end

  if url = System.get_env("AUTH_JWKS_URL") do
    config :assets, auth_jwks_url: url
  end

  if System.get_env("AUTH_JWKS_FETCH_ON_START") in ~w(false 0) do
    config :assets, auth_jwks_fetch_on_start: false
  end

  # s-1070: allow site-scoped Auth JWT issuer / audience overrides outside `:test`.
  case System.get_env("AUTH_JWT_ISSUER") do
    iss when is_binary(iss) ->
      trimmed = String.trim(iss)
      if trimmed != "", do: config(:assets, auth_jwt_issuer: trimmed)

    _ ->
      :ok
  end

  case System.get_env("AUTH_JWT_AUDIENCE") do
    aud when is_binary(aud) ->
      trimmed = String.trim(aud)
      if trimmed != "", do: config(:assets, auth_jwt_audience: trimmed)

    _ ->
      :ok
  end

  # x006b PlaceRead
  if url = System.get_env("WORLD_JWKS_URL") do
    config :assets, world_jwks_url: url
  end

  if System.get_env("WORLD_JWKS_FETCH_ON_START") in ~w(true 1) do
    config :assets, world_jwks_fetch_on_start: true
  end

  if base = System.get_env("WORLD_BASE_URL") do
    config :assets, world_base_url: base
  end

  if iss = System.get_env("WORLD_JWT_ISSUER") do
    config :assets, world_jwt_issuer: iss
  end

  if ttl = System.get_env("PLACE_HASHES_TTL_MS") do
    config :assets, place_hashes_ttl_ms: String.to_integer(ttl)
  end

  # x00b5 SpawnTicket signing key (separate from Origin Cert).
  # Prod requirements live in the `:prod` block below (#365).
  if config_env() != :prod do
    case System.get_env("SPAWN_TICKET_PRIVATE_KEY_PATH") do
      path when is_binary(path) and path != "" ->
        config :assets, spawn_ticket_private_key_path: path

      _ ->
        :ok
    end

    case System.get_env("SPAWN_TICKET_GENERATE_KEY") do
      value when value in ~w(true 1) ->
        config :assets, spawn_ticket_generate_key_on_startup: true

      value when value in ~w(false 0) ->
        config :assets, spawn_ticket_generate_key_on_startup: false

      _ ->
        :ok
    end
  end

  # s-1203 Origin Cert signing key (Ed25519 PKCS#8 PEM; separate from SpawnTicket).
  # Prod requirements live in the `:prod` block below.
  if config_env() != :prod do
    case System.get_env("ORIGIN_CERT_PRIVATE_KEY_PATH") do
      path when is_binary(path) and path != "" ->
        config :assets, cert_signing_private_key_path: path

      _ ->
        :ok
    end

    case System.get_env("ORIGIN_CERT_GENERATE_KEY") do
      value when value in ~w(true 1) ->
        config :assets, cert_signing_generate_key_on_startup: true

      value when value in ~w(false 0) ->
        config :assets, cert_signing_generate_key_on_startup: false

      _ ->
        :ok
    end
  end

  # Validated at boot by Assets.Vcs.Cert.SigningKey.load!/0.
  case System.get_env("ORIGIN_CERT_KID") do
    kid when is_binary(kid) and kid != "" ->
      config :assets, cert_signing_kid: kid

    _ ->
      :ok
  end

  if iss = System.get_env("SPAWN_TICKET_ISSUER") do
    config :assets, spawn_ticket_issuer: iss
  end

  if System.get_env("BIND_ALL") in ~w(true 1) do
    config :assets, AssetsWeb.Endpoint,
      http: [ip: {0, 0, 0, 0}, port: port],
      server: true
  end

  # s-966: optional self-declared operator identity (fail-fast validated in Assets.Application.start/2).
  # `:test` ignores the shell so ExUnit expectations stay pinned to config.exs.
  operator_env = %{
    operator_id: System.get_env("OPERATOR_ID"),
    display_name: System.get_env("OPERATOR_DISPLAY_NAME"),
    handle_domain: System.get_env("OPERATOR_HANDLE_DOMAIN")
  }

  if Enum.any?(operator_env, fn {_k, v} -> not is_nil(v) and v != "" end) do
    config :assets, :operator, operator_env
  end

  # s-1116: operator-approved federated World ledger & explicit public-read blake3 allowlist.
  # `:test` ignores shell env so ExUnit expectations stay pinned to config.exs (default []).
  case System.get_env("ASSETS_FEDERATED_WORLDS_JSON") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      case Jason.decode(raw) do
        {:ok, list} when is_list(list) ->
          config :assets, federated_worlds: list

        _ ->
          raise "ASSETS_FEDERATED_WORLDS_JSON must be a JSON array of federated world objects."
      end
  end

  case System.get_env("ASSETS_PUBLIC_READ_BLAKE3S") do
    blank when blank in [nil, ""] ->
      :ok

    raw ->
      list =
        raw
        |> String.split(",", trim: true)
        |> Enum.map(&(&1 |> String.trim() |> String.downcase()))
        |> Enum.reject(&(&1 == ""))

      config :assets, public_read_blake3s: list
  end
end

# x0075: same as world MANIFEST_SEAL_HASH_BIN — readable in test (CI) and runtime.
if bin = System.get_env("BLAKE3_HASH_BIN") do
  config :assets, blake3_hash_bin: bin
end

if bin = System.get_env("VCS_OBJECT_BIN") do
  config :assets, vcs_object_bin: bin
end

# x008d / x00c9: partition count at **boot host** (not mix release build host).
# test では env を無視（CI/シェル残留で test.exs の 2 を壊さない）。
if config_env() != :test do
  case System.get_env("BLAKE3_HASH_PARTITIONS") do
    nil ->
      config :assets, blake3_hash_partitions: System.schedulers_online()

    raw ->
      trimmed = String.trim(raw)

      count =
        case Integer.parse(trimmed) do
          {n, ""} when n >= 1 ->
            n

          _ ->
            raise "BLAKE3_HASH_PARTITIONS must be an integer >= 1 (got: #{inspect(raw)})"
        end

      config :assets, blake3_hash_partitions: count
  end

  case System.get_env("VCS_OBJECT_PARTITIONS") do
    nil ->
      config :assets, vcs_object_partitions: System.schedulers_online()

    raw ->
      trimmed = String.trim(raw)

      count =
        case Integer.parse(trimmed) do
          {n, ""} when n >= 1 ->
            n

          _ ->
            raise "VCS_OBJECT_PARTITIONS must be an integer >= 1 (got: #{inspect(raw)})"
        end

      config :assets, vcs_object_partitions: count
  end
end

# x00d9: proxies + rate-limit env overrides stay out of test (shell leakage).
if config_env() != :test do
  if proxies = System.get_env("TRUSTED_PROXIES") do
    list =
      proxies
      |> String.split(",", trim: true)
      |> Enum.map(&String.trim/1)
      |> Enum.reject(&(&1 == ""))

    config :assets, trusted_proxies: list
  end

  rate_limit_env_integer = fn name, default ->
    case System.get_env(name) do
      nil ->
        default

      value ->
        case Integer.parse(String.trim(value)) do
          {n, ""} when n >= 1 ->
            n

          _ ->
            raise "#{name} must be an integer >= 1 (got: #{inspect(value)})"
        end
    end
  end

  config :assets, Assets.RateLimit,
    enabled: true,
    limits: %{
      blob_put: %{
        ip: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_BLOB_PUT_IP_LIMIT", 30),
          period_ms: rate_limit_env_integer.("ASSETS_RATE_LIMIT_BLOB_PUT_IP_PERIOD_MS", 60_000)
        },
        user: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_BLOB_PUT_USER_LIMIT", 15),
          period_ms: rate_limit_env_integer.("ASSETS_RATE_LIMIT_BLOB_PUT_USER_PERIOD_MS", 60_000)
        }
      },
      vcs_push: %{
        ip: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_PUSH_IP_LIMIT", 20),
          period_ms: rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_PUSH_IP_PERIOD_MS", 60_000)
        },
        user: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_PUSH_USER_LIMIT", 10),
          period_ms: rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_PUSH_USER_PERIOD_MS", 60_000)
        }
      },
      vcs_negotiate: %{
        ip: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_NEGOTIATE_IP_LIMIT", 60),
          period_ms:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_NEGOTIATE_IP_PERIOD_MS", 60_000)
        },
        user: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_NEGOTIATE_USER_LIMIT", 30),
          period_ms:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_VCS_NEGOTIATE_USER_PERIOD_MS", 60_000)
        }
      },
      spawn_ticket: %{
        ip: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_SPAWN_TICKET_IP_LIMIT", 60),
          period_ms:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_SPAWN_TICKET_IP_PERIOD_MS", 60_000)
        },
        user: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_SPAWN_TICKET_USER_LIMIT", 30),
          period_ms:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_SPAWN_TICKET_USER_PERIOD_MS", 60_000)
        }
      },
      # s-1155: account equipped_avatar GET/PUT/DELETE (IP × auth_sub)
      profile_equipped_avatar: %{
        ip: %{
          limit:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_PROFILE_EQUIPPED_AVATAR_IP_LIMIT", 60),
          period_ms:
            rate_limit_env_integer.(
              "ASSETS_RATE_LIMIT_PROFILE_EQUIPPED_AVATAR_IP_PERIOD_MS",
              60_000
            )
        },
        user: %{
          limit:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_PROFILE_EQUIPPED_AVATAR_USER_LIMIT", 30),
          period_ms:
            rate_limit_env_integer.(
              "ASSETS_RATE_LIMIT_PROFILE_EQUIPPED_AVATAR_USER_PERIOD_MS",
              60_000
            )
        }
      },
      # s-966: unauthenticated pre-connect operator metadata (IP only)
      operator_info: %{
        ip: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_OPERATOR_INFO_IP_LIMIT", 60),
          period_ms:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_OPERATOR_INFO_IP_PERIOD_MS", 60_000)
        }
      },
      # s-1116: unauthenticated/federated external blob GET (IP only)
      blob_get_unauth: %{
        ip: %{
          limit: rate_limit_env_integer.("ASSETS_RATE_LIMIT_BLOB_GET_UNAUTH_IP_LIMIT", 120),
          period_ms:
            rate_limit_env_integer.("ASSETS_RATE_LIMIT_BLOB_GET_UNAUTH_IP_PERIOD_MS", 60_000)
        }
      }
    }
end

if config_env() == :prod do
  secret_key_base =
    System.get_env("SECRET_KEY_BASE") ||
      raise "environment variable SECRET_KEY_BASE is missing."

  database =
    System.get_env("DATABASE_PATH") ||
      raise "environment variable DATABASE_PATH is missing."

  # #365: never fall back to a cwd-relative default in production.
  spawn_ticket_key_path =
    case System.get_env("SPAWN_TICKET_PRIVATE_KEY_PATH") do
      path when is_binary(path) and path != "" ->
        path

      _ ->
        raise "environment variable SPAWN_TICKET_PRIVATE_KEY_PATH is missing (absolute path required)."
    end

  if Path.type(spawn_ticket_key_path) != :absolute do
    raise "SPAWN_TICKET_PRIVATE_KEY_PATH must be an absolute path (got: #{inspect(spawn_ticket_key_path)})"
  end

  # s-1203: same absolute-path contract for the Origin Cert key.
  origin_cert_key_path =
    case System.get_env("ORIGIN_CERT_PRIVATE_KEY_PATH") do
      path when is_binary(path) and path != "" ->
        path

      _ ->
        raise "environment variable ORIGIN_CERT_PRIVATE_KEY_PATH is missing (absolute path required)."
    end

  if Path.type(origin_cert_key_path) != :absolute do
    raise "ORIGIN_CERT_PRIVATE_KEY_PATH must be an absolute path (got: #{inspect(origin_cert_key_path)})"
  end

  config :assets, AssetsWeb.Endpoint,
    http: [ip: {0, 0, 0, 0}, port: port],
    secret_key_base: secret_key_base

  config :assets, Assets.Repo, database: database, pool_size: 5

  config :assets,
    spawn_ticket_private_key_path: spawn_ticket_key_path,
    spawn_ticket_generate_key_on_startup:
      System.get_env("SPAWN_TICKET_GENERATE_KEY") in ~w(true 1),
    cert_signing_private_key_path: origin_cert_key_path,
    cert_signing_generate_key_on_startup: System.get_env("ORIGIN_CERT_GENERATE_KEY") in ~w(true 1)
end
