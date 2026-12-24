defmodule World.Rooms.Scene.SaveTickets do
  @moduledoc """
  Two-phase SpawnTicket verification and batch claim/release for Room Save.

  Guarantees:
  - `verify_all/2` validates every ticket (`spawns` and `asset_tickets`) via
    `World.SpawnTicket.authorize/3` and rejects intra-request `(jti, blake3)` duplicates
    with zero mutation to the consume store.
  - `claim_all/1` atomically claims every pre-verified ticket in order and rolls back
    all already-claimed entries in the batch if a concurrent claim race occurs.
  - `release_on_cas_conflict/2` releases the entire batch on `:scene_revision_conflict`
    while leaving claims burned on other post-claim storage failures (fail-closed).

  Non-guarantees: JWT cryptographic verification rules (owned by `World.SpawnTicket`)
  or scene patch normalization (`World.Rooms.Scene.SavePatches`).

  Internal implementation unit for `World.Rooms.Scene.Save`; external callers should use
  `World.Rooms` or `World.Rooms.Scene`.
  """

  alias World.SpawnTicket

  @type ticket_entry :: %{blake3: String.t(), spawn_ticket: term()}
  @type verified_ticket :: {map(), String.t()}

  @doc false
  @spec verify_all([ticket_entry()], String.t()) ::
          {:ok, [verified_ticket()]}
          | {:error, :spawn_ticket_required | :spawn_ticket_invalid}
  def verify_all(entries, room_id) when is_list(entries) and is_binary(room_id) do
    entries
    |> Enum.reduce_while({:ok, [], MapSet.new()}, &verify_one(&1, &2, room_id))
    |> finalize_verified()
  end

  def verify_all(_, _), do: {:error, :spawn_ticket_invalid}

  @doc false
  @spec claim_all([verified_ticket()]) ::
          {:ok, [verified_ticket()]} | {:error, :spawn_ticket_invalid}
  def claim_all(verified) when is_list(verified) do
    verified
    |> Enum.reduce_while({:ok, []}, &claim_one/2)
    |> finalize_claimed()
  end

  @doc false
  @spec release_all([verified_ticket()]) :: :ok
  def release_all(claimed) when is_list(claimed) do
    Enum.each(claimed, fn
      {%{"jti" => jti}, blake3} when is_binary(jti) and is_binary(blake3) ->
        SpawnTicket.release_claim(jti, blake3)

      _ ->
        :ok
    end)
  end

  @doc false
  @spec release_on_cas_conflict(term(), [verified_ticket()]) :: term()
  def release_on_cas_conflict({:error, :scene_revision_conflict} = err, claimed) do
    release_all(claimed)
    err
  end

  def release_on_cas_conflict(result, _claimed), do: result

  @doc false
  @spec entry_blake3s([ticket_entry()]) :: [String.t()]
  def entry_blake3s(entries) when is_list(entries) do
    Enum.flat_map(entries, fn
      %{blake3: blake3} when is_binary(blake3) and blake3 != "" -> [String.downcase(blake3)]
      _ -> []
    end)
  end

  defp verify_one(%{blake3: blake3, spawn_ticket: ticket}, {:ok, acc, seen}, room_id)
       when is_binary(blake3) do
    with {:ok, claims} <- SpawnTicket.authorize(ticket, room_id, blake3),
         key = {claims["jti"], String.downcase(blake3)},
         false <- MapSet.member?(seen, key) do
      {:cont, {:ok, [{claims, blake3} | acc], MapSet.put(seen, key)}}
    else
      true -> {:halt, {:error, :spawn_ticket_invalid}}
      {:error, _} = err -> {:halt, err}
    end
  end

  defp verify_one(_, _acc, _room_id), do: {:halt, {:error, :spawn_ticket_invalid}}

  defp finalize_verified({:ok, acc, _seen}), do: {:ok, Enum.reverse(acc)}
  defp finalize_verified({:error, _} = err), do: err

  defp claim_one({claims, blake3}, {:ok, acc}) do
    case SpawnTicket.claim_authorized(claims, blake3) do
      :ok ->
        {:cont, {:ok, [{claims, blake3} | acc]}}

      {:error, _} = err ->
        release_all(acc)
        {:halt, err}
    end
  end

  defp finalize_claimed({:ok, acc}), do: {:ok, Enum.reverse(acc)}
  defp finalize_claimed({:error, _} = err), do: err
end
