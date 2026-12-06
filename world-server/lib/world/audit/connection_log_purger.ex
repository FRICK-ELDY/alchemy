defmodule World.Audit.ConnectionLogPurger do
  @moduledoc """
  x014c: periodic deletion of `World.Audit.ConnectionAuditLog` rows past retention.

  Guarantees: each tick runs `ConnectionAuditLog.purge_older_than/2` with
  `:connection_audit_retention_days` (default 90). The first tick fires shortly after boot
  (capped by the interval) so frequent restarts cannot starve the purge. No Oban / new
  dependency.

  Config `:world, :connection_audit_purge_ms` (default 3_600_000; `0` or non-positive
  disables the ticker — ExUnit calls `purge_older_than/2` directly so Sandbox owners are
  not raced by background DELETEs).

  Non-guarantees: that rows are purged while the ticker is disabled (`0`);
  exact wall-clock alignment; multi-node coordination; recovery of purged
  rows.
  """

  use GenServer

  require Logger

  alias World.Audit.ConnectionAuditLog

  @default_tick_ms :timer.hours(1)
  @initial_delay_ms :timer.seconds(30)

  @spec start_link(keyword()) :: GenServer.on_start()
  def start_link(opts \\ []) do
    GenServer.start_link(__MODULE__, opts, name: __MODULE__)
  end

  @impl GenServer
  def init(_opts) do
    interval = tick_ms()

    if interval > 0 do
      schedule_tick(min(interval, @initial_delay_ms))
    else
      Logger.info("connection audit purge disabled (:connection_audit_purge_ms <= 0)")
    end

    {:ok, %{}}
  end

  @impl GenServer
  def handle_info(:tick, state) do
    case tick_ms() do
      interval when interval > 0 ->
        case ConnectionAuditLog.purge_older_than() do
          {:ok, n} when n > 0 ->
            Logger.info("connection audit purge: deleted=#{n}")

          {:ok, _} ->
            :ok

          {:error, reason} ->
            Logger.warning("connection audit purge failed: #{inspect(reason)}")
        end

        schedule_tick(interval)

      _ ->
        :ok
    end

    {:noreply, state}
  end

  def handle_info(_msg, state), do: {:noreply, state}

  defp schedule_tick(interval) when is_integer(interval) and interval > 0 do
    Process.send_after(self(), :tick, interval)
  end

  defp tick_ms do
    case Application.get_env(:world, :connection_audit_purge_ms, @default_tick_ms) do
      n when is_integer(n) and n > 0 -> n
      _ -> 0
    end
  end
end
