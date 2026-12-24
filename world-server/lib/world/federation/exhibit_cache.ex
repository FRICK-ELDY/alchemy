defmodule World.Federation.ExhibitCache do
  @moduledoc """
  Independent in-memory ETS cache for federated exhibits received from approved peers (s-1115).

  Guarantees:
  - Strictly isolated from the `rooms` SQLite table; external exhibits never enter `rooms`.
  - Reads (`list_active_exhibits/1`) are O(n) ETS lookups with zero outbound HTTP calls,
    so peer outages never delay `/api/v1/rooms` or `/api/v1/federation/exhibits`.
  - `purge_operator/1` immediately removes all cached exhibits for an operator (used on
    unilateral A-side `suspended` or `receive_exhibits=false`).
  - Expired exhibits (`expires_at <= now`) are filtered out fail-closed on every read,
    and failed refreshes never extend an existing entry's `expires_at`.

  Non-guarantees:
  - Persistence across `world-server` restarts (the background fetcher repopulates from peers).
  - Real-time entry availability on the remote peer (exhibit listing != room admission).
  """

  @table :world_federation_exhibit_cache

  @type exhibit :: %{
          operator_id: String.t(),
          operator_name: String.t(),
          exhibit_id: String.t(),
          title: String.t(),
          entry_endpoint: String.t(),
          content_rating: String.t(),
          updated_at: String.t(),
          expires_at: String.t()
        }

  @type entry :: %{
          exhibits: [exhibit()],
          fetched_at: DateTime.t(),
          expires_at: DateTime.t()
        }

  @doc "Creates the ETS table if it does not already exist (called during application startup)."
  @spec ensure_table!() :: :ok
  def ensure_table! do
    case :ets.whereis(@table) do
      :undefined ->
        :ets.new(@table, [:named_table, :set, :public, read_concurrency: true])
        :ok

      _tid ->
        :ok
    end
  end

  @doc "Replaces all cached exhibits for `operator_id`. An empty list clears the operator's slot."
  @spec put_exhibits(String.t(), [exhibit()], DateTime.t(), DateTime.t()) :: :ok
  def put_exhibits(operator_id, [], _fetched_at, _expires_at) when is_binary(operator_id) do
    purge_operator(operator_id)
  end

  def put_exhibits(operator_id, exhibits, %DateTime{} = fetched_at, %DateTime{} = expires_at)
      when is_binary(operator_id) and is_list(exhibits) do
    ensure_table!()

    :ets.insert(
      @table,
      {operator_id, %{exhibits: exhibits, fetched_at: fetched_at, expires_at: expires_at}}
    )

    :ok
  end

  @doc "Immediately deletes all cached exhibits for `operator_id` (unilateral stop)."
  @spec purge_operator(String.t()) :: :ok
  def purge_operator(operator_id) when is_binary(operator_id) do
    ensure_table!()
    :ets.delete(@table, operator_id)
    :ok
  end

  @doc "Clears all cached exhibits (primarily for tests)."
  @spec clear_all() :: :ok
  def clear_all do
    ensure_table!()
    :ets.delete_all_objects(@table)
    :ok
  end

  @doc """
  Returns all non-expired cached exhibits for currently allowed operator IDs.

  When `allowed_operator_ids` is a `MapSet`, only exhibits whose `operator_id` is in the set
  are returned (defense-in-depth for unilateral A-side stop).
  """
  @spec list_active_exhibits(MapSet.t(String.t()) | :all, DateTime.t()) :: [exhibit()]
  def list_active_exhibits(allowed_operator_ids \\ :all, now \\ DateTime.utc_now()) do
    ensure_table!()

    :ets.tab2list(@table)
    |> Enum.flat_map(fn {operator_id, %{exhibits: exhibits, expires_at: slot_exp}} ->
      allowed? =
        allowed_operator_ids == :all or MapSet.member?(allowed_operator_ids, operator_id)

      if allowed? and DateTime.compare(slot_exp, now) == :gt do
        Enum.filter(exhibits, &exhibit_unexpired?(&1, now))
      else
        []
      end
    end)
    |> Enum.sort_by(fn ex -> {ex.operator_id, ex.exhibit_id} end)
  end

  @doc "Returns the raw cache entry for `operator_id` (diagnostics / tests)."
  @spec get_entry(String.t()) :: {:ok, entry()} | :miss
  def get_entry(operator_id) when is_binary(operator_id) do
    ensure_table!()

    case :ets.lookup(@table, operator_id) do
      [{^operator_id, entry}] -> {:ok, entry}
      [] -> :miss
    end
  end

  defp exhibit_unexpired?(%{expires_at: exp_iso}, now) when is_binary(exp_iso) do
    case DateTime.from_iso8601(exp_iso) do
      {:ok, exp_dt, 0} -> DateTime.compare(exp_dt, now) == :gt
      _ -> false
    end
  end

  defp exhibit_unexpired?(_, _), do: false
end
