defmodule World.TestPruneMetaHelpers do
  @moduledoc """
  Controls the `:last_prune_ms` meta of the TTL ledgers (s-1185) in tests.

  Guarantees: `isolate_last_prune!/1` restores the previous value (or absence) on test exit.
  Non-guarantees: isolation from concurrently running tests — use with `async: false`.
  """

  import ExUnit.Callbacks, only: [on_exit: 1]

  @doc "Start from the never-pruned (fresh VM) state and restore the original meta on exit."
  @spec isolate_last_prune!(module()) :: :ok
  def isolate_last_prune!(ledger) do
    key = meta_key(ledger)
    original = :persistent_term.get(key, :unset)

    on_exit(fn ->
      case original do
        :unset -> :persistent_term.erase(key)
        value -> :persistent_term.put(key, value)
      end
    end)

    :persistent_term.erase(key)
    :ok
  end

  @doc "Pretend the last prune ran `ago_ms` milliseconds ago."
  @spec put_last_prune_ago!(module(), non_neg_integer()) :: :ok
  def put_last_prune_ago!(ledger, ago_ms) do
    :persistent_term.put(meta_key(ledger), System.monotonic_time(:millisecond) - ago_ms)
  end

  defp meta_key(ledger), do: {ledger, :last_prune_ms}
end
