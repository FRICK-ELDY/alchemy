defmodule World.Verifier.DefaultRippleEngine do
  @moduledoc """
  OSS default ripple engine: permission-based Save ACL, `:ok` for other kinds.

  Guarantees (Save): room `owner_sub` may despawn any canonical non-user-root
  entities (including a full wipe). Non-owner writers (`editor_subs`) may Save
  overlay merges / spawns / duplicates / patches, but **any** canonical
  non-user-root despawn is `{:reject, :canonical_despawn_forbidden}`. Missing
  `actor_sub` with a non-empty canonical despawn list is fail-closed reject.
  Non-guarantees: proprietary ripple heuristics; live Frame Spot-Check (plan B).

  Replace via `:world, :ripple_engine` for private plugins. `NoopRippleEngine`
  remains available for tests that need an always-`:ok` hook.
  """

  @behaviour World.Verifier.RippleEngine

  @impl true
  def verify_ripple(_room_id, :save, context) when is_map(context) do
    canonical_despawns = canonical_despawns(context)

    cond do
      canonical_despawns == [] ->
        :ok

      owner_actor?(context) ->
        :ok

      true ->
        {:reject, :canonical_despawn_forbidden}
    end
  end

  def verify_ripple(_room_id, _kind, _context), do: :ok

  defp owner_actor?(context) do
    actor = context_get(context, :actor_sub)
    owner = context_get(context, :owner_sub)
    is_binary(actor) and is_binary(owner) and actor != "" and actor == owner
  end

  defp canonical_despawns(context) do
    case context_get(context, :canonical_despawns) do
      list when is_list(list) -> list
      _ -> []
    end
  end

  defp context_get(context, key) when is_atom(key) do
    case Map.fetch(context, key) do
      {:ok, value} -> value
      :error -> Map.get(context, Atom.to_string(key))
    end
  end
end
