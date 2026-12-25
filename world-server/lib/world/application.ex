defmodule World.Application do
  @moduledoc false

  use Application

  alias World.Federation.ExhibitCache
  alias World.HttpPop.Nonce
  alias World.Moderation.VerifySlots
  alias World.Relay.HealthMonitor
  alias World.Rooms.RoomKeyGrace

  @impl true
  def start(_type, _args) do
    World.Operator.validate_config!()
    World.Metrics.ensure_table()
    RoomKeyGrace.ensure_table()
    World.RoomParticipants.ensure_table!()
    World.SpawnTicket.ensure_consume_table!()
    Nonce.ensure_table!()
    VerifySlots.ensure_table()
    ExhibitCache.ensure_table!()
    HealthMonitor.ensure_table()
    # #323: cache openssl detect + warm CLI before first CSR-bearing /tokens.
    World.MtlsIssuer.warmup()

    children =
      [
        WorldWeb.Telemetry,
        World.RateLimit,
        World.Repo,
        {Phoenix.PubSub, name: World.PubSub},
        World.Token.Keys,
        World.Auth.Jwks,
        World.Assets.Jwks,
        World.PlaceHashes,
        # x007e: periodic room_key rotate (ROOM_KEY_ROTATE_HOURS; 0 = off)
        World.Rooms.RoomKeyRotator,
        # x0080: active → dormant when host lease expires
        World.Rooms.HostLeaseSweeper,
        # x014c: 90-day purge of connection-metadata audit rows
        World.Audit.ConnectionLogPurger,
        # x0075 / x008d: manifest-seal-hash Port pool (PartitionSupervisor; no poolboy).
        # Partitions from runtime.exs / test.exs; fallback only if key unset.
        {PartitionSupervisor,
         child_spec: {World.ManifestSealHash.Worker, []},
         name: World.ManifestSealHash.Partitioner,
         partitions: hash_partitions(:world, :manifest_seal_hash_partitions),
         with_arguments: fn [opts], partition ->
           [Keyword.put(opts, :partition, partition)]
         end},
        # x0153: voice-report intake Port pool (lazy Port open; missing binary never blocks boot)
        {PartitionSupervisor,
         child_spec: {World.Moderation.VoiceReportPort, []},
         name: World.Moderation.VoiceReportPort.Partitioner,
         partitions: voice_report_partitions(),
         with_arguments: fn [opts], partition ->
           [Keyword.put(opts, :partition, partition)]
         end},
        # x0153: retention / stale-pending sweep for voice reports (clip first, then row)
        World.Moderation.VoiceReportPurger,
        # s-1115: background exhibit federation fetcher (interval 0 in test)
        World.Federation.Fetcher,
        # s-1118: multi-relay health monitor & ETS selection cache (interval 0 in test)
        World.Relay.HealthMonitor,
        # x007a: dedicated loopback Bandit — never on Endpoint
        World.Metrics.Server,
        WorldWeb.Endpoint
      ] ++ zenoh_children()

    opts = [strategy: :one_for_one, name: World.Supervisor]
    Supervisor.start_link(children, opts)
  end

  defp zenoh_children do
    case Application.get_env(:world, :zenoh_adapter, World.Network.Zenoh.ZenohexAdapter) do
      World.Network.Zenoh.ZenohexAdapter ->
        [World.Network.Zenoh.ZenohexAdapter]

      World.Network.Zenoh.LocalStubAdapter ->
        [World.Network.Zenoh.LocalStubAdapter]

      other ->
        raise ArgumentError,
              "unsupported :world :zenoh_adapter #{inspect(other)}; expected ZenohexAdapter or LocalStubAdapter"
    end
  end

  # x0153: concurrent intake parses (each Port is one OS process). Small fixed default.
  defp voice_report_partitions do
    case Application.get_env(:world, :voice_report_port_partitions, 2) do
      n when is_integer(n) and n >= 1 -> n
      _ -> 2
    end
  end

  defp hash_partitions(app, key) do
    case Application.get_env(app, key) do
      n when is_integer(n) and n >= 1 -> n
      _ -> System.schedulers_online()
    end
  end

  @impl true
  def config_change(changed, _new, removed) do
    WorldWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
