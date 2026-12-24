defmodule World.Rooms.Scene.SavePatches.Duplicate do
  @moduledoc """
  S12 in-room duplicate patch normalization and source provenance verification.

  Guarantees:
  - Duplicate patches cannot inject arbitrary `blake3` hashes to bypass `SpawnTicket`;
    each duplicated entry's `blake3` / `half_extent` shape must match a source entry
    in the pre-despawn room pool (or an earlier authorized spawn / duplicate).
  - User-root entity IDs are rejected for target, source, and parent IDs.
  - Entry count cap (`World.SceneBudget.max_entries/0`) is enforced before appending.

  Non-guarantees: SpawnTicket cryptographic verification, database CAS, or parent
  cycle detection after subsequent parent patches.

  Internal implementation unit for `World.Rooms.Scene.SavePatches`.
  """

  import World.Rooms.Scene.SavePatches,
    only: [
      accumulate_normalized_patch: 3,
      finish_patch_acc: 1,
      optional_spawn_u32: 4,
      parse_patch_u32: 3,
      patch_map_get: 3,
      reject_user_root_spawn_id: 1
    ]

  import World.Rooms.Scene.Storage,
    only: [
      entry_entity_id: 1,
      entry_float: 4,
      entry_string: 2
    ]

  alias World.Rooms.Scene.SavePatches.CreatedNode

  @duplicate_scale_max 1000.0

  @doc """
  Validate and normalize a list of S12 duplicate patch payloads.
  """
  @spec normalize_duplicate_patches(term()) :: {:ok, [map()]} | {:error, :invalid_entry}
  def normalize_duplicate_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_save_duplicate_entry/1)
    end)
    |> finish_patch_acc()
  end

  def normalize_duplicate_patches(_), do: {:error, :invalid_entry}

  @doc """
  Append session-duplicated entries verified against pre-despawn room sources.
  """
  @spec apply_save_duplicates([map()], [map()], [map()]) ::
          {:ok, [map()]} | {:error, :invalid_entry | :scene_entries_exceeded}
  def apply_save_duplicates(entries, [], _source_pool), do: {:ok, entries}

  def apply_save_duplicates(entries, duplicates, source_pool)
      when is_list(entries) and is_list(duplicates) and is_list(source_pool) do
    if length(entries) + length(duplicates) > World.SceneBudget.max_entries() do
      {:error, :scene_entries_exceeded}
    else
      present_ids = MapSet.new(entries, &entry_entity_id/1)
      sources_by_id = Map.new(source_pool, fn entry -> {entry_entity_id(entry), entry} end)

      case Enum.reduce_while(
             duplicates,
             {:ok, Enum.reverse(entries), present_ids, sources_by_id},
             &append_save_duplicate/2
           ) do
        {:ok, rev, _ids, _sources} -> {:ok, Enum.reverse(rev)}
        {:error, _} = err -> err
      end
    end
  end

  defp normalize_save_duplicate_entry(item) when is_map(item) do
    with {:ok, entity_id} <- parse_positive_patch_u32(item, "entity_id", :entity_id),
         :ok <- reject_user_root_spawn_id(entity_id),
         {:ok, source_entity_id} <-
           parse_positive_patch_u32(item, "source_entity_id", :source_entity_id),
         :ok <- reject_user_root_spawn_id(source_entity_id),
         {:ok, blake3} <- normalize_duplicate_blake3(item),
         {:ok, half_extent} <- normalize_duplicate_half_extent(item),
         {:ok, flags} <- optional_spawn_u32(item, "flags", :flags, 0),
         {:ok, parent_entity_id} <-
           optional_spawn_u32(item, "parent_entity_id", :parent_entity_id, 0),
         :ok <- reject_user_root_parent_id(parent_entity_id),
         {:ok, pos} <- normalize_duplicate_pos(item),
         {:ok, color} <- normalize_duplicate_color(item),
         {:ok, scale} <- normalize_duplicate_scale(item),
         {:ok, quat} <- normalize_duplicate_quat(item),
         {:ok, name} <- CreatedNode.normalize_optional_name(item),
         {:ok, active} <- CreatedNode.normalize_optional_active(item),
         {:ok, owner_sub} <- CreatedNode.normalize_optional_owner_sub(item) do
      {:ok,
       %{
         source_entity_id: source_entity_id,
         entry:
           build_duplicate_scene_entry(
             %{
               entity_id: entity_id,
               blake3: blake3,
               half_extent: half_extent,
               flags: flags,
               parent_entity_id: parent_entity_id,
               name: name,
               active: active,
               edit_scope_owner_sub: owner_sub
             },
             pos,
             color,
             scale,
             quat
           )
       }}
    end
  end

  defp normalize_save_duplicate_entry(_), do: {:error, :invalid_entry}

  defp reject_user_root_parent_id(0), do: :ok
  defp reject_user_root_parent_id(id), do: reject_user_root_spawn_id(id)

  defp normalize_duplicate_pos(item) do
    with {:ok, x} <- parse_duplicate_number(item, "x", :x, 0.0),
         {:ok, y} <- parse_duplicate_number(item, "y", :y, 1.5),
         {:ok, z} <- parse_duplicate_number(item, "z", :z, 2.0) do
      {:ok, {x, y, z}}
    end
  end

  defp normalize_duplicate_color(item) do
    with {:ok, r} <- parse_duplicate_number(item, "r", :r, 0.85),
         {:ok, g} <- parse_duplicate_number(item, "g", :g, 0.85),
         {:ok, b} <- parse_duplicate_number(item, "b", :b, 0.9),
         {:ok, a} <- parse_duplicate_number(item, "a", :a, 1.0) do
      {:ok, {r, g, b, a}}
    end
  end

  defp build_duplicate_scene_entry(meta, {x, y, z}, {r, g, b, a}, {sx, sy, sz}, {qx, qy, qz, qw}) do
    %{
      "entity_id" => meta.entity_id,
      "blake3" => meta.blake3,
      "x" => x,
      "y" => y,
      "z" => z,
      "qx" => qx,
      "qy" => qy,
      "qz" => qz,
      "qw" => qw,
      "sx" => sx,
      "sy" => sy,
      "sz" => sz,
      "r" => r,
      "g" => g,
      "b" => b,
      "a" => a,
      "half_extent" => meta.half_extent,
      "flags" => meta.flags,
      "parent_entity_id" => meta.parent_entity_id,
      "name" => meta.name,
      "active" => meta.active,
      "edit_scope_owner_sub" => meta.edit_scope_owner_sub
    }
  end

  defp parse_positive_patch_u32(item, str_key, atom_key) do
    case parse_patch_u32(item, str_key, atom_key) do
      {:ok, id} when id > 0 -> {:ok, id}
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_duplicate_blake3(item) do
    case patch_map_get(item, "blake3", :blake3) do
      :absent ->
        {:ok, ""}

      "" ->
        {:ok, ""}

      blake3 when is_binary(blake3) and byte_size(blake3) == 64 ->
        lower = String.downcase(blake3)

        if Regex.match?(~r/^[0-9a-f]{64}$/, lower) do
          {:ok, lower}
        else
          {:error, :invalid_entry}
        end

      _ ->
        {:error, :invalid_entry}
    end
  end

  defp normalize_duplicate_half_extent(item) do
    case patch_map_get(item, "half_extent", :half_extent) do
      :absent -> {:ok, 0.0}
      v when is_number(v) and v >= 0.0 -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_duplicate_scale(item) do
    with {:ok, sx} <- parse_duplicate_scale_axis(item, "sx", :sx),
         {:ok, sy} <- parse_duplicate_scale_axis(item, "sy", :sy),
         {:ok, sz} <- parse_duplicate_scale_axis(item, "sz", :sz) do
      {:ok, {sx, sy, sz}}
    end
  end

  defp parse_duplicate_scale_axis(item, str_key, atom_key) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, 1.0}
      v when is_number(v) and v > 0.0 and v <= @duplicate_scale_max -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_duplicate_quat(item) do
    with {:ok, qx} <- parse_duplicate_number(item, "qx", :qx, 0.0),
         {:ok, qy} <- parse_duplicate_number(item, "qy", :qy, 0.0),
         {:ok, qz} <- parse_duplicate_number(item, "qz", :qz, 0.0),
         {:ok, qw} <- parse_duplicate_number(item, "qw", :qw, 1.0),
         true <- Enum.all?([qx, qy, qz, qw], &(abs(&1) <= 1.0e6)) do
      norm_sq = qx * qx + qy * qy + qz * qz + qw * qw
      if norm_sq > 1.0e-12, do: {:ok, {qx, qy, qz, qw}}, else: {:error, :invalid_entry}
    else
      false -> {:error, :invalid_entry}
      err -> err
    end
  end

  defp parse_duplicate_number(item, str_key, atom_key, default) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, default}
      v when is_number(v) -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp append_save_duplicate(
         %{source_entity_id: source_id, entry: entry},
         {:ok, acc, present_ids, sources}
       ) do
    with :ok <- reject_save_duplicate_conflict(entry, present_ids),
         {:ok, source} <- fetch_duplicate_source(sources, source_id),
         :ok <- verify_duplicate_matches_source(entry, source) do
      eid = entry["entity_id"]
      next_ids = MapSet.put(present_ids, eid)
      next_sources = Map.put(sources, eid, entry)
      {:cont, {:ok, [entry | acc], next_ids, next_sources}}
    else
      {:error, _} = err -> {:halt, err}
    end
  end

  defp reject_save_duplicate_conflict(entry, present_ids) do
    eid = entry["entity_id"]
    parent = entry["parent_entity_id"] || 0

    cond do
      MapSet.member?(present_ids, eid) -> {:error, :invalid_entry}
      parent != 0 and not MapSet.member?(present_ids, parent) -> {:error, :invalid_entry}
      true -> :ok
    end
  end

  defp fetch_duplicate_source(sources, source_id) do
    case Map.fetch(sources, source_id) do
      {:ok, source} -> {:ok, source}
      :error -> {:error, :invalid_entry}
    end
  end

  defp verify_duplicate_matches_source(entry, source) do
    raw_blake3 = entry_string(source, "blake3") || entry_string(source, :blake3) || ""
    src_blake3 = String.downcase(raw_blake3)
    src_he = entry_float(source, "half_extent", :half_extent, 0.0)
    verify_duplicate_shape(src_blake3, src_he, entry["blake3"], entry["half_extent"])
  end

  defp verify_duplicate_shape(src_blake3, _src_he, dup_blake3, dup_he) when src_blake3 != "" do
    if dup_blake3 == src_blake3 and dup_he == 0.0, do: :ok, else: {:error, :invalid_entry}
  end

  defp verify_duplicate_shape("", src_he, "", dup_he) when src_he > 0.0 do
    if abs(dup_he - src_he) <= 1.0e-5, do: :ok, else: {:error, :invalid_entry}
  end

  defp verify_duplicate_shape("", _src_he, "", dup_he) when dup_he == 0.0, do: :ok
  defp verify_duplicate_shape(_, _, _, _), do: {:error, :invalid_entry}
end
