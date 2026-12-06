defmodule World.Moderation.VerifySlots do
  @moduledoc """
  x0153: global cap on simultaneous Ed25519 verification passes for voice reports.

  A clip carries up to thousands of signatures, so unbounded parallel verification would let a
  handful of requests starve the scheduler. `with_slot/1` runs `fun` only when fewer than
  `:voice_report_verify_concurrency` passes are in flight; otherwise it returns
  `{:error, :verification_busy}` immediately (the HTTP layer answers 503 + `retry-after`).

  Guarantees: a slot is released on normal return, raise, throw and exit of `fun`; the counter
  never goes negative; a crashed holder cannot leak a slot (release runs in the caller's own
  `after`).

  Non-guarantees: fairness / queueing (callers retry); a process killed with `:kill` between
  acquire and release leaks its slot until restart (ETS counter is node-local and in-memory).
  """

  alias World.Moderation.VoiceReportConfig

  @table :world_voice_verify_slots

  @doc false
  def ensure_table do
    if :ets.whereis(@table) == :undefined do
      :ets.new(@table, [:named_table, :public, :set, write_concurrency: true])
      :ets.insert(@table, {:inflight, 0})
    end

    :ok
  rescue
    ArgumentError -> :ok
  end

  @spec with_slot((-> result)) :: result | {:error, :verification_busy} when result: var
  def with_slot(fun) when is_function(fun, 0) do
    case acquire() do
      :ok ->
        try do
          fun.()
        after
          release()
        end

      {:error, :busy} ->
        {:error, :verification_busy}
    end
  end

  @doc "Try to take a slot (pair with `release/0`; prefer `with_slot/1`)."
  @spec acquire() :: :ok | {:error, :busy}
  def acquire do
    max = VoiceReportConfig.verify_concurrency()

    if :ets.update_counter(@table, :inflight, {2, 1}) <= max do
      :ok
    else
      release()
      {:error, :busy}
    end
  end

  @spec release() :: :ok
  def release do
    # Floor at 0 so a stray extra release can never open more slots than configured.
    :ets.update_counter(@table, :inflight, {2, -1, 0, 0})
    :ok
  end

  @doc false
  def inflight, do: :ets.lookup_element(@table, :inflight, 2)
end
