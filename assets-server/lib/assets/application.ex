defmodule Assets.Application do
  @moduledoc false

  use Application

  alias Assets.Vcs.Cert

  @impl true
  def start(_type, _args) do
    Assets.Operator.validate_config!()
    # s-1203: fail-closed before any child starts when the Origin Cert key is unusable.
    Cert.load_signing_key!()

    if Application.fetch_env!(:assets, :cas_backend) == :local do
      File.mkdir_p!(Application.fetch_env!(:assets, :cas_path))
    end

    Assets.Metrics.ensure_table()
    Assets.PlaceRead.ensure_verify_cache!()

    children =
      [
        AssetsWeb.Telemetry,
        # x00d9: HTTP RL + VCS push per-sub concurrency gate
        Assets.RateLimit,
        Assets.Vcs.PushGate,
        Assets.Repo,
        {Phoenix.PubSub, name: Assets.PubSub},
        Assets.Auth.Jwks,
        Assets.World.Jwks,
        Assets.World.FederatedWorlds,
        Assets.SpawnTicket.Keys,
        Assets.PlaceHashCache,
        # x0075 / x008d: blake3-hash Port pool (PartitionSupervisor; no poolboy).
        # Partitions from runtime.exs / test.exs; fallback only if key unset.
        {PartitionSupervisor,
         child_spec: {Assets.Blake3.Worker, []},
         name: Assets.Blake3.Partitioner,
         partitions: hash_partitions(:assets, :blake3_hash_partitions),
         with_arguments: fn [opts], partition ->
           [Keyword.put(opts, :partition, partition)]
         end},
        # x00c9: vcs-object Port pool (JSON encode/verify for Spatial VCS).
        {PartitionSupervisor,
         child_spec: {Assets.VcsObject.Worker, []},
         name: Assets.VcsObject.Partitioner,
         partitions: hash_partitions(:assets, :vcs_object_partitions),
         with_arguments: fn [opts], partition ->
           [Keyword.put(opts, :partition, partition)]
         end}
      ] ++
        maybe_child(
          Application.get_env(:assets, :quota_reserved_reaper_start, true),
          Assets.Quota.ReservedReaper
        ) ++
        maybe_child(
          Application.get_env(:assets, :orphan_cas_gc_start, true),
          Assets.CAS.OrphanGc
        ) ++
        [
          # x0049: dedicated loopback Bandit — never on Endpoint (Tunnel peer spoof)
          Assets.Metrics.Server,
          AssetsWeb.Endpoint
        ]

    opts = [strategy: :one_for_one, name: Assets.Supervisor]
    Supervisor.start_link(children, opts)
  end

  defp maybe_child(true, child), do: [child]
  defp maybe_child(false, _child), do: []

  defp hash_partitions(app, key) do
    case Application.get_env(app, key) do
      n when is_integer(n) and n >= 1 -> n
      _ -> System.schedulers_online()
    end
  end

  @impl true
  def config_change(changed, _new, removed) do
    AssetsWeb.Endpoint.config_change(changed, removed)
    :ok
  end
end
