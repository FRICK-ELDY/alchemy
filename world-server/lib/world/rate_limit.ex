defmodule World.RateLimit do
  @moduledoc """
  World-facing wrapper around `AlchemyRateLimit` (x0071 / x010f).

  Short-window buckets (`room_token_*_short` / `room_catalog_*_short`) pair with
  optional `:short` axis config for burst 429 (issue #363).
  """

  @buckets [
    room_create_ip: {:room_create, :ip},
    room_create_user: {:room_create, :user},
    room_token_ip: {:room_token, :ip},
    room_token_ip_short: {:room_token, :ip, :short},
    room_token_user: {:room_token, :user},
    room_token_user_short: {:room_token, :user, :short},
    room_visibility_ip: {:room_visibility, :ip},
    room_visibility_user: {:room_visibility, :user},
    # x00d2 / x010f: catalog + epoch probe
    room_catalog_ip: {:room_catalog, :ip},
    room_catalog_ip_short: {:room_catalog, :ip, :short},
    room_catalog_user: {:room_catalog, :user},
    room_catalog_user_short: {:room_catalog, :user, :short},
    room_key_epoch_ip: {:room_key_epoch, :ip},
    room_key_epoch_jti: {:room_key_epoch, :jti},
    # x0084: host Room Token / PlaceRead scope
    host_seal_ip: {:host_seal, :ip},
    host_seal_jti: {:host_seal, :jti},
    host_scene_ip: {:host_scene, :ip},
    host_scene_jti: {:host_scene, :jti},
    place_read_ip: {:place_read, :ip},
    place_read_jti: {:place_read, :jti},
    # x0153: voice report intake (Port parse + signature work per request)
    voice_report_ip: {:voice_report, :ip},
    voice_report_ip_short: {:voice_report, :ip, :short},
    voice_report_user: {:voice_report, :user},
    voice_report_user_short: {:voice_report, :user, :short}
  ]

  @type limit_config :: AlchemyRateLimit.limit_config()

  def child_spec(opts) do
    %{
      id: __MODULE__,
      start: {__MODULE__, :start_link, [opts]},
      type: :worker,
      restart: :permanent,
      shutdown: 5000
    }
  end

  def start_link(opts \\ []) do
    AlchemyRateLimit.start_link(
      Keyword.merge(
        [
          name: __MODULE__,
          table: :world_rate_limit,
          otp_app: :world,
          config_key: __MODULE__,
          telemetry_prefix: [:world, :rate_limit],
          log_event: "world.rate_limit.throttle",
          buckets: @buckets
        ],
        opts
      )
    )
  end

  @spec hit(atom(), String.t(), limit_config()) :: :ok | {:error, :rate_limited}
  def hit(bucket, key, config) do
    AlchemyRateLimit.hit(__MODULE__, bucket, key, config)
  end

  @doc false
  def reset do
    AlchemyRateLimit.reset(__MODULE__)
  end
end
