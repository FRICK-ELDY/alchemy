defmodule World.Relay do
  @moduledoc """
  Public facade for multi-relay configuration, health monitoring, and failover selection (s-1118).

  Guarantees:
  - `select_relay/0` returns a currently healthy, enabled relay node from the lock-free ETS
    health snapshot, or `{:error, :relay_unavailable}` fail-closed when no relay can serve.
  - Exposes health status inspection and runtime overload/failure feedback without leaking
    internal GenServer or ETS details to controllers.

  Non-guarantees:
  - Public relay auto-discovery or commercial revenue-sharing.
  - Multi-relay Zenoh bridging for a single room.
  """

  alias World.Relay.HealthMonitor
  alias World.Relay.Node

  @doc "Selects the best currently healthy relay node."
  @spec select_relay() :: {:ok, Node.t()} | {:error, :relay_unavailable}
  defdelegate select_relay(), to: HealthMonitor

  @doc "Selects the best currently healthy relay node at an explicit monotonic timestamp (ms)."
  @spec select_relay(integer()) :: {:ok, Node.t()} | {:error, :relay_unavailable}
  defdelegate select_relay(now_ms), to: HealthMonitor

  @doc "Lists all configured relay nodes."
  @spec list_nodes() :: [Node.t()]
  defdelegate list_nodes(), to: HealthMonitor

  @doc "Lists `{node, status}` tuples for all configured relay nodes."
  @spec list_status() :: [{Node.t(), HealthMonitor.node_status()}]
  defdelegate list_status(), to: HealthMonitor

  @doc "Gets `{node, status}` for a specific `relay_id`."
  @spec get_status(String.t()) :: {:ok, {Node.t(), HealthMonitor.node_status()}} | :error
  defdelegate get_status(relay_id), to: HealthMonitor

  @doc "Triggers a synchronous health probe across enabled relays."
  @spec check_all_now(keyword()) :: :ok
  defdelegate check_all_now(opts \\ []), to: HealthMonitor

  @doc "Marks a relay as overloaded (`429`) for `retry_after_secs`."
  @spec report_overloaded(String.t(), pos_integer()) :: :ok | {:error, :unknown_relay}
  defdelegate report_overloaded(relay_id, retry_after_secs \\ 5), to: HealthMonitor

  @doc "Marks a relay as unhealthy with exponential backoff."
  @spec report_unhealthy(String.t(), term()) :: :ok | {:error, :unknown_relay}
  defdelegate report_unhealthy(relay_id, reason \\ :reported_unhealthy), to: HealthMonitor

  @doc "Reloads configured relays from Application env or an explicit node list."
  @spec reload([Node.t() | map() | keyword()] | :env) :: :ok | {:error, term()}
  defdelegate reload(source \\ :env), to: HealthMonitor
end
