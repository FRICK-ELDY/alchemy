defmodule Auth.WorldNotify.Dispatcher do
  @moduledoc """
  Polls `relation_outbox` and delivers pending rows to world (x00d7 / **x0111**).

  Guarantees: 2xx marks delivered; non-2xx / transport errors schedule backoff retry;
  due rows are claimed with `FOR UPDATE SKIP LOCKED`; delivered rows are purged by age;
  at most one interval `:drain` timer (`timer_ref` in state); social `kick/0` uses a
  distinct `:kick` message that does **not** start a new poll chain; lag gauges are
  refreshed after each drain for loopback Prometheus.
  Non-guarantees: cross-node lease beyond Postgres row locks; at-most-once before world
  `relation_events` record (after record, world returns already_applied).
  """

  use GenServer

  require Logger

  alias Auth.Metrics
  alias Auth.WorldNotify
  alias Auth.WorldNotify.Outbox

  @default_interval_ms 1_000
  @base_backoff_ms 1_000
  @max_backoff_ms 60_000
  @purge_every_drains 60

  def start_link(opts \\ []) do
    GenServer.start_link(__MODULE__, opts, name: __MODULE__)
  end

  @doc "Wake the poller immediately (after social TX commit). Does not spawn a timer chain."
  @spec kick() :: :ok
  def kick do
    case Process.whereis(__MODULE__) do
      nil -> :ok
      pid -> send(pid, :kick)
    end

    :ok
  end

  @doc "Synchronously drain due pending rows (tests / ops)."
  @spec drain_now() :: non_neg_integer()
  def drain_now do
    case Process.whereis(__MODULE__) do
      nil -> do_drain()
      _pid -> GenServer.call(__MODULE__, :drain)
    end
  end

  @impl true
  def init(opts) do
    interval = Keyword.get(opts, :interval_ms, @default_interval_ms)
    state = schedule(%{interval_ms: interval, drains: 0, timer_ref: nil})
    {:ok, state}
  end

  @impl true
  def handle_call(:drain, _from, state) do
    count = do_drain()
    {:reply, count, maybe_purge(%{state | drains: state.drains + 1})}
  end

  @impl true
  def handle_info(:drain, state) do
    _ = do_drain()
    state = maybe_purge(%{state | drains: state.drains + 1})
    {:noreply, schedule(state)}
  end

  def handle_info(:kick, state) do
    _ = do_drain()
    # Kick must not call schedule/1 — that was the timer-proliferation bug (P0-4).
    {:noreply, maybe_purge(%{state | drains: state.drains + 1})}
  end

  defp schedule(%{interval_ms: interval_ms, timer_ref: prev} = state) do
    if is_reference(prev) do
      # false ⇒ already delivered; drop a queued :drain so we never stack chains.
      if Process.cancel_timer(prev) == false do
        flush_drain_messages()
      end
    end

    ref = Process.send_after(self(), :drain, interval_ms)
    %{state | timer_ref: ref}
  end

  defp flush_drain_messages do
    receive do
      :drain -> flush_drain_messages()
    after
      0 -> :ok
    end
  end

  defp maybe_purge(%{drains: drains} = state) when rem(drains, @purge_every_drains) == 0 do
    purged = Outbox.purge_delivered()

    if purged > 0 do
      Logger.info("WorldNotify.Dispatcher purged delivered_outbox=#{purged}")
    end

    state
  end

  defp maybe_purge(state), do: state

  defp do_drain do
    count =
      Outbox.claim_due()
      |> Enum.reduce(0, fn row, acc ->
        case deliver_one(row) do
          :ok -> acc + 1
          :error -> acc
        end
      end)

    refresh_lag_metrics()
    count
  end

  defp refresh_lag_metrics do
    stats = Outbox.lag_stats()
    Metrics.put(:relation_outbox_pending, stats.pending)

    Metrics.put(
      :relation_outbox_oldest_next_attempt_age_seconds,
      stats.oldest_next_attempt_age_seconds
    )

    Metrics.put(:relation_outbox_max_attempts, stats.max_attempts)
    :ok
  end

  defp deliver_one(%Outbox{} = row) do
    case WorldNotify.http_deliver(Outbox.payload(row)) do
      :ok ->
        _ = Outbox.mark_delivered(row)
        :ok

      {:error, reason} ->
        backoff = backoff_ms(row.attempts)
        _ = Outbox.mark_retry(row, reason, backoff)

        Logger.warning(
          "WorldNotify.Dispatcher retry event_id=#{row.id} reason=#{inspect(reason)}"
        )

        :error
    end
  end

  defp backoff_ms(attempts) when is_integer(attempts) and attempts >= 0 do
    exp = min(attempts, 6)
    min(@base_backoff_ms * Integer.pow(2, exp), @max_backoff_ms)
  end
end
