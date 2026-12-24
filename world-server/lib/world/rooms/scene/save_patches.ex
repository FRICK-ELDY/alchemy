defmodule World.Rooms.Scene.SavePatches do
  @moduledoc """
  Pure normalization and application of Save patches (spawns, duplicates, despawns, parents, fields, components).

  Guarantees:
  - All patch payloads are validated and normalized without touching storage.
  - Parent reparenting rejects cycles (`:parent_cycle`) and dangling parents.
  - Duplicate patches verify source provenance against pre-despawn entries + authorized spawns.
  - User-root entity IDs are rejected from spawn/duplicate/despawn patch operations.

  Non-guarantees: database CAS, SceneBudget byte-size checks, RippleEngine ACL checks.

  Submodules:
  - `World.Rooms.Scene.SavePatches.Normalize` — pure validation and normalization of Save patches
  - `World.Rooms.Scene.SavePatches.Duplicate` — duplicate patch normalization and source provenance verification
  - `World.Rooms.Scene.SavePatches.Apply` — spawn/despawn/parent/field application and parent-cycle detection

  Internal implementation unit for `World.Rooms.Scene.Save`; external callers should use
  `World.Rooms` or `World.Rooms.Scene`.
  """

  alias World.Rooms.Scene.SavePatches.Apply
  alias World.Rooms.Scene.SavePatches.CreatedNode
  alias World.Rooms.Scene.SavePatches.Duplicate
  alias World.Rooms.Scene.SavePatches.Normalize

  @doc false
  @spec normalize_save_patches(map()) :: {:ok, map()} | {:error, :invalid_entry}
  defdelegate normalize_save_patches(patches), to: Normalize

  @doc false
  @spec apply_save_spawns([map()], [map()]) :: {:ok, [map()]} | {:error, :invalid_entry}
  defdelegate apply_save_spawns(entries, spawns), to: Apply

  @doc false
  @spec apply_save_created_nodes([map()], [map()]) ::
          {:ok, [map()]} | {:error, :invalid_entry | :scene_entries_exceeded}
  defdelegate apply_save_created_nodes(entries, created_nodes), to: CreatedNode

  @doc false
  @spec apply_save_duplicates([map()], [map()], [map()]) ::
          {:ok, [map()]} | {:error, :invalid_entry | :scene_entries_exceeded}
  defdelegate apply_save_duplicates(entries, duplicates, source_pool), to: Duplicate

  @doc false
  @spec apply_save_despawns([map()], [non_neg_integer()]) ::
          {:ok, [map()]} | {:error, :invalid_entry}
  defdelegate apply_save_despawns(entries, despawns), to: Apply

  @doc false
  @spec apply_save_patches([map()], [map()], [map()]) ::
          {:ok, [map()]} | {:error, :invalid_entry | :parent_cycle}
  defdelegate apply_save_patches(entries, parents, fields), to: Apply

  @doc false
  @spec reject_user_root_spawn_id(non_neg_integer()) :: :ok | {:error, :invalid_entry}
  def reject_user_root_spawn_id(entity_id) do
    if World.Protocol.user_root_band?(entity_id) do
      {:error, :invalid_entry}
    else
      :ok
    end
  end

  @doc false
  @spec patch_field(map(), String.t(), atom(), term()) :: term()
  def patch_field(map, str_key, atom_key, default) do
    Map.get(map, str_key) || Map.get(map, atom_key) || default
  end

  @doc false
  @spec patch_map_get(map(), String.t(), atom()) :: term() | :absent
  def patch_map_get(item, str_key, atom_key) when is_map(item) do
    case Map.fetch(item, str_key) do
      {:ok, v} ->
        v

      :error ->
        case Map.fetch(item, atom_key) do
          {:ok, v} -> v
          :error -> :absent
        end
    end
  end

  @doc false
  @spec parse_patch_u32(map(), String.t(), atom()) ::
          {:ok, non_neg_integer()} | {:error, :invalid_entry}
  def parse_patch_u32(item, str_key, atom_key) do
    case Map.get(item, str_key) || Map.get(item, atom_key) do
      nil -> {:error, :invalid_entry}
      v -> parse_u32_value(v)
    end
  end

  @doc false
  @spec parse_u32_value(term()) :: {:ok, non_neg_integer()} | {:error, :invalid_entry}
  def parse_u32_value(v) when is_integer(v) and v >= 0 and v <= 0xFFFFFFFF, do: {:ok, v}
  def parse_u32_value(_), do: {:error, :invalid_entry}

  @doc false
  @spec optional_spawn_u32(map(), String.t(), atom(), non_neg_integer()) ::
          {:ok, non_neg_integer()} | {:error, :invalid_entry}
  def optional_spawn_u32(item, str_key, atom_key, default) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, default}
      v -> parse_u32_value(v)
    end
  end

  @doc false
  @spec accumulate_normalized_patch(term(), {:ok, [term()]}, (term() ->
                                                                {:ok, term()} | {:error, atom()})) ::
          {:cont, {:ok, [term()]}} | {:halt, {:error, atom()}}
  def accumulate_normalized_patch(item, {:ok, acc}, normalize_fun) do
    case normalize_fun.(item) do
      {:ok, patch} -> {:cont, {:ok, [patch | acc]}}
      {:error, _} = err -> {:halt, err}
    end
  end

  @doc false
  @spec finish_patch_acc({:ok, [term()]} | {:error, atom()}) ::
          {:ok, [term()]} | {:error, atom()}
  def finish_patch_acc({:ok, acc}), do: {:ok, Enum.reverse(acc)}
  def finish_patch_acc({:error, _} = err), do: err

  @doc false
  @spec entry_entity_id_eq?(term(), non_neg_integer()) :: boolean()
  def entry_entity_id_eq?(entry, entity_id) when is_map(entry) do
    case Map.get(entry, "entity_id") || Map.get(entry, :entity_id) do
      ^entity_id -> true
      _ -> false
    end
  end

  def entry_entity_id_eq?(_, _), do: false
end
