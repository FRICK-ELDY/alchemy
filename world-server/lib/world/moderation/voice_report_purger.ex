defmodule World.Moderation.VoiceReportPurger do
  @moduledoc """
  x0153: periodic `World.Moderation.VoiceReports.purge/1` (retention, closed cases, stale
  `pending` rows).

  Guarantees: each tick deletes the clip **before** the row and keeps the row when the object
  delete fails, so the next tick retries; each tick also retries every orphan-object tombstone
  (an object whose row is already gone) until its delete succeeds; the first tick fires shortly after boot (capped by the
  interval) so frequent restarts cannot starve the sweep. No Oban / new dependency.

  Config `:world, :voice_report_purge_ms` (default 3_600_000; `0` or non-positive disables the
  ticker — ExUnit calls `purge/1` directly so Sandbox owners are not raced).

  Non-guarantees: sweep while disabled; wall-clock alignment; multi-node coordination;
  recovery of deleted cases.
  """

  use GenServer

  require Logger

  alias World.Moderation.VoiceReports

  @default_tick_ms :timer.hours(1)
  @initial_delay_ms :timer.seconds(60)

  @spec start_link(keyword()) :: GenServer.on_start()
  def start_link(opts \\ []), do: GenServer.start_link(__MODULE__, opts, name: __MODULE__)

  @impl GenServer
  def init(_opts) do
    interval = tick_ms()

    if interval > 0 do
      schedule_tick(min(interval, @initial_delay_ms))
    else
      Logger.info("voice report purge disabled (:voice_report_purge_ms <= 0)")
    end

    {:ok, %{}}
  end

  @impl GenServer
  def handle_info(:tick, state) do
    case tick_ms() do
      interval when interval > 0 ->
        sweep()
        schedule_tick(interval)

      _ ->
        :ok
    end

    {:noreply, state}
  end

  def handle_info(_msg, state), do: {:noreply, state}

  defp sweep do
    case VoiceReports.purge() do
      {:ok, %{deleted: 0, failed: 0, orphans_deleted: 0, orphans_failed: 0}} ->
        :ok

      {:ok, counts} ->
        Logger.info(
          "voice report purge: deleted=#{counts.deleted} deferred=#{counts.failed} " <>
            "orphans_deleted=#{counts.orphans_deleted} orphans_deferred=#{counts.orphans_failed}"
        )

      {:error, reason} ->
        Logger.warning("voice report purge failed: #{inspect(reason)}")
    end
  end

  defp schedule_tick(interval), do: Process.send_after(self(), :tick, interval)

  defp tick_ms do
    case Application.get_env(:world, :voice_report_purge_ms, @default_tick_ms) do
      n when is_integer(n) and n > 0 -> n
      _ -> 0
    end
  end
end
