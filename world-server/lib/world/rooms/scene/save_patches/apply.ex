defmodule World.Rooms.Scene.SavePatches.Apply do
  @moduledoc """
  Pure application of normalized Save patches (`spawns`, `despawns`, `parents`, `fields`)
  and parent-hierarchy cycle rejection.

  Guarantees:
  - Spawns reject duplicate `entity_id` and dangling non-zero `parent_entity_id`.
  - Despawns reject user-root entity IDs and missing targets.
  - Parent reparenting rejects dangling parents and cycles (`:parent_cycle`).

  Non-guarantees: duplicate provenance verification (`SavePatches.Duplicate`),
  database CAS, or SceneBudget byte-size enforcement.

  Internal implementation unit for `World.Rooms.Scene.SavePatches`.
  """

  import World.Rooms.Scene.SavePatches,
    only: [
      entry_entity_id_eq?: 2,
      reject_user_root_spawn_id: 1
    ]

  import World.Rooms.Scene.Storage, only: [entry_entity_id: 1]

  @doc """
  Append normalized spawn entries to `entries`, rejecting ID collisions and dangling parents.
  """
  @spec apply_save_spawns([map()], [map()]) :: {:ok, [map()]} | {:error, :invalid_entry}
  def apply_save_spawns(entries, []), do: {:ok, entries}

  def apply_save_spawns(entries, spawns) when is_list(entries) and is_list(spawns) do
    # Prepend on reversed base → O(n); final reverse restores order.
    case Enum.reduce_while(spawns, {:ok, Enum.reverse(entries)}, &append_save_spawn/2) do
      {:ok, rev} -> {:ok, Enum.reverse(rev)}
      {:error, _} = err -> err
    end
  end

  @doc """
  Remove normalized despawn entity IDs from `entries`, rejecting user-root or missing IDs.
  """
  @spec apply_save_despawns([map()], [non_neg_integer()]) ::
          {:ok, [map()]} | {:error, :invalid_entry}
  def apply_save_despawns(entries, []), do: {:ok, entries}

  def apply_save_despawns(entries, despawns) when is_list(entries) and is_list(despawns) do
    Enum.reduce_while(despawns, {:ok, entries}, fn eid, {:ok, acc} ->
      case remove_mesh_entry_by_id(acc, eid) do
        {:ok, rest} -> {:cont, {:ok, rest}}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  @doc """
  Apply normalized parent and field patches to `entries` and reject parent cycles.
  """
  @spec apply_save_patches([map()], [map()], [map()]) ::
          {:ok, [map()]} | {:error, :invalid_entry | :parent_cycle}
  def apply_save_patches(entries, parents, fields) when is_list(entries) do
    with {:ok, after_parents} <- apply_parent_patches(entries, parents),
         {:ok, after_fields} <- apply_field_patches(after_parents, fields),
         :ok <- reject_parent_cycles(after_fields) do
      {:ok, after_fields}
    end
  end

  defp append_save_spawn(spawn, {:ok, acc}) do
    case reject_save_spawn_conflict(spawn, acc) do
      :ok -> {:cont, {:ok, [spawn | acc]}}
      {:error, _} = err -> {:halt, err}
    end
  end

  # Parent must already exist in acc (prior entries or earlier spawns in this batch).
  defp reject_save_spawn_conflict(spawn, acc) do
    eid = spawn["entity_id"]
    parent = spawn["parent_entity_id"] || 0

    cond do
      Enum.any?(acc, &entry_entity_id_eq?(&1, eid)) ->
        {:error, :invalid_entry}

      parent != 0 and is_nil(Enum.find(acc, &entry_entity_id_eq?(&1, parent))) ->
        {:error, :invalid_entry}

      true ->
        :ok
    end
  end

  # Save-time despawn: allow removing any non-user-root scene entry (Mesh, Box, or duplicated Box).
  defp remove_mesh_entry_by_id(entries, entity_id) do
    with :ok <- reject_user_root_spawn_id(entity_id),
         {[_target], rest} <-
           Enum.split_with(entries, fn e -> entry_entity_id(e) == entity_id end) do
      {:ok, rest}
    else
      _ -> {:error, :invalid_entry}
    end
  end

  defp apply_parent_patches(entries, []), do: {:ok, entries}

  defp apply_parent_patches(entries, parents) do
    Enum.reduce_while(parents, {:ok, entries}, fn %{entity_id: eid, parent_entity_id: pid},
                                                  {:ok, acc} ->
      case patch_entry_parent(acc, eid, pid) do
        {:ok, next} -> {:cont, {:ok, next}}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp patch_entry_parent(entries, entity_id, parent_entity_id) do
    case Enum.find_index(entries, &entry_entity_id_eq?(&1, entity_id)) do
      nil ->
        {:error, :invalid_entry}

      idx ->
        if parent_entity_id != 0 and
             is_nil(Enum.find(entries, &entry_entity_id_eq?(&1, parent_entity_id))) do
          {:error, :invalid_entry}
        else
          entry = Enum.at(entries, idx)
          updated = put_entry_value(entry, "parent_entity_id", parent_entity_id)
          {:ok, List.replace_at(entries, idx, updated)}
        end
    end
  end

  defp apply_field_patches(entries, []), do: {:ok, entries}

  defp apply_field_patches(entries, fields) do
    Enum.reduce_while(fields, {:ok, entries}, fn patch, {:ok, acc} ->
      case patch_entry_fields(acc, patch) do
        {:ok, next} -> {:cont, {:ok, next}}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp patch_entry_fields(entries, %{entity_id: entity_id} = patch) do
    case Enum.find_index(entries, &entry_entity_id_eq?(&1, entity_id)) do
      nil ->
        {:error, :invalid_entry}

      idx ->
        entry =
          Enum.at(entries, idx)
          |> maybe_put_entry_key(patch, :flags, "flags")
          |> maybe_put_entry_key(patch, :r, "r")
          |> maybe_put_entry_key(patch, :g, "g")
          |> maybe_put_entry_key(patch, :b, "b")
          |> maybe_put_entry_key(patch, :a, "a")
          |> maybe_put_entry_key(patch, :blake3, "blake3")
          |> maybe_put_entry_key(patch, :x, "x")
          |> maybe_put_entry_key(patch, :y, "y")
          |> maybe_put_entry_key(patch, :z, "z")
          |> maybe_put_entry_key(patch, :qx, "qx")
          |> maybe_put_entry_key(patch, :qy, "qy")
          |> maybe_put_entry_key(patch, :qz, "qz")
          |> maybe_put_entry_key(patch, :qw, "qw")
          |> maybe_put_entry_key(patch, :sx, "sx")
          |> maybe_put_entry_key(patch, :sy, "sy")
          |> maybe_put_entry_key(patch, :sz, "sz")
          |> maybe_put_entry_key(patch, :name, "name")
          |> maybe_put_entry_key(patch, :active, "active")
          |> maybe_put_entry_key(patch, :edit_scope_owner_sub, "edit_scope_owner_sub")

        {:ok, List.replace_at(entries, idx, entry)}
    end
  end

  defp maybe_put_entry_key(entry, patch, atom_key, str_key) do
    case Map.fetch(patch, atom_key) do
      {:ok, v} -> put_entry_value(entry, str_key, v)
      :error -> entry
    end
  end

  defp put_entry_value(entry, key, value) when is_map(entry) do
    atom = String.to_existing_atom(key)

    cond do
      Map.has_key?(entry, key) -> Map.put(entry, key, value)
      Map.has_key?(entry, atom) -> Map.put(entry, atom, value)
      true -> Map.put(entry, key, value)
    end
  rescue
    ArgumentError -> Map.put(entry, key, value)
  end

  defp entry_parent_id(entry) when is_map(entry) do
    case Map.get(entry, "parent_entity_id") || Map.get(entry, :parent_entity_id) do
      n when is_integer(n) and n >= 0 -> n
      _ -> 0
    end
  end

  defp reject_parent_cycles(entries) when is_list(entries) do
    parent_of =
      Map.new(entries, fn e ->
        eid = Map.get(e, "entity_id") || Map.get(e, :entity_id)
        {eid, entry_parent_id(e)}
      end)

    ids = MapSet.new(Map.keys(parent_of))

    Enum.reduce_while(Map.keys(parent_of), :ok, fn eid, :ok ->
      case walk_parent_chain(parent_of, eid, ids, MapSet.new()) do
        :ok -> {:cont, :ok}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp walk_parent_chain(_parent_of, 0, _ids, _seen), do: :ok

  defp walk_parent_chain(parent_of, entity_id, ids, seen) do
    cond do
      MapSet.member?(seen, entity_id) ->
        {:error, :parent_cycle}

      not MapSet.member?(ids, entity_id) ->
        # Dangling non-zero parent already rejected at patch time; treat as cycle-safe stop.
        :ok

      true ->
        parent = Map.get(parent_of, entity_id, 0)
        walk_parent_chain(parent_of, parent, ids, MapSet.put(seen, entity_id))
    end
  end
end
