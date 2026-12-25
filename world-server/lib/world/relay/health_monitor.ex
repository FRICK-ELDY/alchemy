defmodule World.Relay.HealthMonitor do
  @moduledoc """
  Background relay health monitor and atomic lock-free ETS status cache (s-1118).

  Guarantees:
  - Publishes relay node configuration and current health state as a single atomic ETS record
    (`{:snapshot, entries}` in `:world_relay_health`) so concurrent `select_relay/0` reads
    never observe a transient empty or partial table during updates.
  - Runs `/health` probes concurrently via `Task.async_stream` so unreachable relays do not
    serialize or starve GenServer calls.
  - Evicts relays returning HTTP `429` (honoring `Retry-After`) or overload markers in `/health`
    and automatically restores them once healthy again.
  - Fails closed (`{:error, :relay_unavailable}`) when all relays are disabled, down, or
    overloaded.

  Non-guarantees:
  - Real-time sub-second outage detection between poll intervals unless callers invoke
    `report_overloaded/2` or `report_unhealthy/2`.
  - Cross-node cluster synchronization of relay health state.
  """

  use GenServer

  alias World.Relay.HealthProbe
  alias World.Relay.Node
  alias World.Relay.Selector

  @table :world_relay_health
  @snapshot_key :snapshot
  @probe_concurrency 8

  @type node_status :: %{
          relay_id: String.t(),
          status: :healthy | :unhealthy | :overloaded | :disabled,
          latency_ms: non_neg_integer() | nil,
          failures: non_neg_integer(),
          next_check_ms: integer() | nil,
          cooldown_until_ms: integer() | nil,
          last_error: term() | nil,
          last_checked_ms: integer() | nil
        }

  # ── ETS table & lock-free atomic snapshot reads ──────────────────────────────

  @doc "Ensures the ETS table for atomic relay health snapshots exists."
  @spec ensure_table() :: :ok
  def ensure_table do
    case :ets.whereis(@table) do
      :undefined ->
        :ets.new(@table, [
          :named_table,
          :public,
          :set,
          read_concurrency: true
        ])

        :ok

      _ ->
        :ok
    end
  end

  @doc "Selects the best healthy relay node directly from the atomic ETS snapshot."
  @spec select_relay(integer()) :: {:ok, Node.t()} | {:error, :relay_unavailable}
  def select_relay(now_ms \\ System.monotonic_time(:millisecond)) do
    read_snapshot() |> Selector.select(now_ms)
  end

  @doc "Returns all configured relay nodes currently loaded in ETS."
  @spec list_nodes() :: [Node.t()]
  def list_nodes do
    read_snapshot() |> Enum.map(fn {node, _status} -> node end)
  end

  @doc "Returns `{node, status}` entries for all configured relays."
  @spec list_status() :: [{Node.t(), node_status()}]
  def list_status, do: read_snapshot()

  @doc "Looks up the `{node, status}` entry for a single `relay_id`."
  @spec get_status(String.t()) :: {:ok, {Node.t(), node_status()}} | :error
  def get_status(relay_id) when is_binary(relay_id) do
    case Enum.find(read_snapshot(), fn {node, _status} -> node.relay_id == relay_id end) do
      nil -> :error
      entry -> {:ok, entry}
    end
  end

  defp read_snapshot do
    ensure_table()

    case :ets.lookup(@table, @snapshot_key) do
      [{@snapshot_key, entries}] when is_list(entries) -> entries
      _ -> []
    end
  end

  # ── GenServer client API ─────────────────────────────────────────────────────

  @doc "Starts the relay health monitor GenServer."
  def start_link(opts \\ []) do
    GenServer.start_link(__MODULE__, opts, name: __MODULE__)
  end

  @doc """
  Triggers a synchronous health check pass across all enabled relays with a `health_url`.

  Options:
  - `:http_fun` — injectable HTTP probe function (defaults to `HealthProbe.default_http_get/2`)
  - `:now_ms` — injectable monotonic timestamp in milliseconds
  - `:timeout_ms` — per-request timeout in milliseconds
  - `:force` — when `true` (default), bypasses backoff `next_check_ms` for immediate probing
  """
  @spec check_all_now(keyword()) :: :ok
  def check_all_now(opts \\ []) do
    GenServer.call(__MODULE__, {:check_all_now, opts}, 30_000)
  end

  @doc """
  Marks `relay_id` as overloaded (`429`) and evicts it from selection for `retry_after_secs`.
  Disabled nodes remain `:disabled`.
  """
  @spec report_overloaded(String.t(), pos_integer(), integer()) :: :ok | {:error, :unknown_relay}
  def report_overloaded(
        relay_id,
        retry_after_secs \\ HealthProbe.default_retry_after_secs(),
        now_ms \\ System.monotonic_time(:millisecond)
      )
      when is_binary(relay_id) do
    GenServer.call(__MODULE__, {:report_overloaded, relay_id, retry_after_secs, now_ms})
  end

  @doc """
  Marks `relay_id` as unhealthy (e.g. connect/allocation failure) and applies backoff.
  Disabled nodes remain `:disabled`.
  """
  @spec report_unhealthy(String.t(), term(), integer()) :: :ok | {:error, :unknown_relay}
  def report_unhealthy(
        relay_id,
        reason \\ :reported_unhealthy,
        now_ms \\ System.monotonic_time(:millisecond)
      )
      when is_binary(relay_id) do
    GenServer.call(__MODULE__, {:report_unhealthy, relay_id, reason, now_ms})
  end

  @doc """
  Reloads relay nodes from Application env (or an explicit list of node specs) and atomically
  updates ETS.
  """
  @spec reload([Node.t() | map() | keyword()] | :env) :: :ok | {:error, term()}
  def reload(source \\ :env) do
    GenServer.call(__MODULE__, {:reload, source})
  end

  @doc false
  @spec compute_backoff_ms(pos_integer(), pos_integer()) :: pos_integer()
  defdelegate compute_backoff_ms(base_ms, failures), to: HealthProbe

  # ── GenServer callbacks ──────────────────────────────────────────────────────

  @impl true
  def init(_opts) do
    ensure_table()
    nodes = Node.load_from_env!()
    interval_ms = configured_interval_ms()
    timeout_ms = configured_timeout_ms()

    state = %{
      nodes: nodes,
      statuses: initial_statuses(nodes),
      interval_ms: interval_ms,
      timeout_ms: timeout_ms,
      timer_ref: nil
    }

    sync_ets(state.nodes, state.statuses)
    {:ok, state, {:continue, :initial_schedule}}
  end

  @impl true
  def handle_continue(:initial_schedule, state) do
    state =
      if state.interval_ms > 0 do
        run_and_schedule(state, false, [])
      else
        state
      end

    {:noreply, state}
  end

  @impl true
  def handle_info(:poll, state) do
    state = %{state | timer_ref: nil}
    {:noreply, run_and_schedule(state, false, [])}
  end

  @impl true
  def handle_call({:check_all_now, opts}, _from, state) do
    force = Keyword.get(opts, :force, true)
    new_statuses = probe_nodes(state.nodes, state.statuses, state, force, opts)
    sync_ets(state.nodes, new_statuses)
    {:reply, :ok, %{state | statuses: new_statuses}}
  end

  def handle_call({:report_overloaded, relay_id, retry_after_secs, now_ms}, _from, state) do
    case Map.get(state.statuses, relay_id) do
      nil ->
        {:reply, {:error, :unknown_relay}, state}

      %{status: :disabled} ->
        {:reply, :ok, state}

      prev ->
        secs = HealthProbe.clamp_retry_after(retry_after_secs)

        updated = %{
          prev
          | status: :overloaded,
            failures: prev.failures + 1,
            cooldown_until_ms: now_ms + secs * 1_000,
            next_check_ms: now_ms + secs * 1_000,
            last_error: {:overloaded, secs},
            last_checked_ms: now_ms
        }

        new_statuses = Map.put(state.statuses, relay_id, updated)
        sync_ets(state.nodes, new_statuses)
        {:reply, :ok, %{state | statuses: new_statuses}}
    end
  end

  def handle_call({:report_unhealthy, relay_id, reason, now_ms}, _from, state) do
    case Map.get(state.statuses, relay_id) do
      nil ->
        {:reply, {:error, :unknown_relay}, state}

      %{status: :disabled} ->
        {:reply, :ok, state}

      prev ->
        failures = prev.failures + 1
        base_ms = effective_backoff_base_ms(state.interval_ms)
        delay_ms = HealthProbe.compute_backoff_ms(base_ms, failures)

        updated = %{
          prev
          | status: :unhealthy,
            failures: failures,
            next_check_ms: now_ms + delay_ms,
            last_error: reason,
            last_checked_ms: now_ms
        }

        new_statuses = Map.put(state.statuses, relay_id, updated)
        sync_ets(state.nodes, new_statuses)
        {:reply, :ok, %{state | statuses: new_statuses}}
    end
  end

  def handle_call({:reload, source}, _from, state) do
    loaded =
      case source do
        :env -> Node.load_from_env()
        list when is_list(list) -> Node.parse_list(list)
        other -> {:error, {:invalid_reload_source, other}}
      end

    case loaded do
      {:ok, nodes} ->
        statuses = initial_statuses(nodes)
        sync_ets(nodes, statuses)
        {:reply, :ok, %{state | nodes: nodes, statuses: statuses}}

      {:error, _} = err ->
        {:reply, err, state}
    end
  end

  # ── Internal helpers ─────────────────────────────────────────────────────────

  defp run_and_schedule(state, force, opts) do
    new_statuses = probe_nodes(state.nodes, state.statuses, state, force, opts)
    sync_ets(state.nodes, new_statuses)
    schedule_next(%{state | statuses: new_statuses})
  end

  defp schedule_next(%{interval_ms: ms} = state) when is_integer(ms) and ms > 0 do
    ref = Process.send_after(self(), :poll, ms)
    %{state | timer_ref: ref}
  end

  defp schedule_next(state), do: state

  defp probe_nodes(nodes, statuses, state, force, opts) do
    now_ms = Keyword.get(opts, :now_ms, System.monotonic_time(:millisecond))
    http_fun = Keyword.get(opts, :http_fun, &HealthProbe.default_http_get/2)
    timeout_ms = Keyword.get(opts, :timeout_ms, state.timeout_ms)
    base_ms = effective_backoff_base_ms(state.interval_ms)

    nodes
    |> Task.async_stream(
      fn node ->
        prev = Map.fetch!(statuses, node.relay_id)
        updated = safe_probe_one(node, prev, now_ms, timeout_ms, base_ms, force, http_fun)
        {node.relay_id, updated}
      end,
      max_concurrency: @probe_concurrency,
      ordered: true,
      timeout: timeout_ms + 1_000,
      on_timeout: :kill_task
    )
    |> Enum.zip(nodes)
    |> Enum.reduce(statuses, fn
      {{:ok, {relay_id, updated}}, _node}, acc ->
        Map.put(acc, relay_id, updated)

      {{:exit, reason}, node}, acc ->
        prev = Map.fetch!(acc, node.relay_id)

        Map.put(
          acc,
          node.relay_id,
          mark_probe_crash(prev, now_ms, base_ms, {:probe_exit, reason})
        )
    end)
  end

  defp safe_probe_one(node, prev, now_ms, timeout_ms, base_ms, force, http_fun) do
    HealthProbe.probe_one(node, prev, now_ms, timeout_ms, base_ms, force, http_fun)
  rescue
    e ->
      mark_probe_crash(prev, now_ms, base_ms, {:probe_exception, Exception.message(e)})
  catch
    kind, reason ->
      mark_probe_crash(prev, now_ms, base_ms, {:probe_crash, {kind, reason}})
  end

  defp mark_probe_crash(prev, now_ms, base_ms, error) do
    failures = prev.failures + 1
    delay_ms = HealthProbe.compute_backoff_ms(base_ms, failures)

    %{
      prev
      | status: :unhealthy,
        failures: failures,
        next_check_ms: now_ms + delay_ms,
        last_error: error,
        last_checked_ms: now_ms
    }
  end

  defp initial_statuses(nodes) do
    Map.new(nodes, fn node ->
      status = if node.enabled, do: :healthy, else: :disabled

      {node.relay_id,
       %{
         relay_id: node.relay_id,
         status: status,
         latency_ms: nil,
         failures: 0,
         next_check_ms: nil,
         cooldown_until_ms: nil,
         last_error: nil,
         last_checked_ms: nil
       }}
    end)
  end

  defp sync_ets(nodes, statuses) do
    ensure_table()

    entries =
      nodes
      |> Enum.sort_by(& &1.relay_id)
      |> Enum.map(fn node -> {node, Map.fetch!(statuses, node.relay_id)} end)

    :ets.insert(@table, {@snapshot_key, entries})
  end

  defp effective_backoff_base_ms(interval_ms) when is_integer(interval_ms) and interval_ms > 0,
    do: interval_ms

  defp effective_backoff_base_ms(_), do: HealthProbe.default_interval_ms()

  defp configured_interval_ms do
    default = HealthProbe.default_interval_ms()

    case Application.get_env(:world, :relay_health_check_interval_ms, default) do
      ms when is_integer(ms) and ms >= 0 -> ms
      _ -> default
    end
  end

  defp configured_timeout_ms do
    default = HealthProbe.default_timeout_ms()

    case Application.get_env(:world, :relay_health_timeout_ms, default) do
      ms when is_integer(ms) and ms > 0 -> ms
      _ -> default
    end
  end
end
