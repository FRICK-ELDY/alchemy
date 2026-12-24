defmodule World.Rooms.Scene.SavePatches.CreatedNode do
  @moduledoc """
  s-1104 non-CAS session-created node patch normalization and application.

  Guarantees:
  - `created_nodes` entries are strictly non-CAS (`blake3 == ""`); any non-empty
    `blake3` is rejected fail-closed with `:invalid_entry` so `SpawnTicket`
    provenance on CAS `spawns` is never weakened.
  - User-root entity IDs are rejected for both `entity_id` and `parent_entity_id`.
  - Sparse node attributes (`name`, `active`, `edit_scope_owner_sub`) enforce
    UTF-8, no ASCII control characters, and byte-length ceilings.
  - Entry count cap (`World.SceneBudget.max_entries/0`) is enforced before appending.

  Non-guarantees: database CAS, parent-cycle detection after later `parents` patches,
  or `SpawnTicket` verification.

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

  import World.Rooms.Scene.Storage, only: [entry_entity_id: 1]

  @scale_max 1000.0
  @max_node_name_bytes 64
  @max_owner_sub_bytes 128

  @doc """
  Validate and normalize a list of `created_nodes` patch payloads.
  """
  @spec normalize_created_node_patches(term()) :: {:ok, [map()]} | {:error, :invalid_entry}
  def normalize_created_node_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_created_node_entry/1)
    end)
    |> finish_patch_acc()
  end

  def normalize_created_node_patches(_), do: {:error, :invalid_entry}

  @doc """
  Append normalized non-CAS `created_nodes` entries, rejecting ID collisions,
  dangling parents, and `SceneBudget.max_entries/0` overflow.
  """
  @spec apply_save_created_nodes([map()], [map()]) ::
          {:ok, [map()]} | {:error, :invalid_entry | :scene_entries_exceeded}
  def apply_save_created_nodes(entries, []), do: {:ok, entries}

  def apply_save_created_nodes(entries, created_nodes)
      when is_list(entries) and is_list(created_nodes) do
    if length(entries) + length(created_nodes) > World.SceneBudget.max_entries() do
      {:error, :scene_entries_exceeded}
    else
      present_ids = MapSet.new(entries, &entry_entity_id/1)

      case Enum.reduce_while(
             created_nodes,
             {:ok, Enum.reverse(entries), present_ids},
             &append_created_node/2
           ) do
        {:ok, rev, _ids} -> {:ok, Enum.reverse(rev)}
        {:error, _} = err -> err
      end
    end
  end

  @doc """
  Validate an optional UTF-8 node `name` (<= 64 bytes, no ASCII control characters).
  """
  @spec normalize_optional_name(map()) :: {:ok, String.t()} | {:error, :invalid_entry}
  def normalize_optional_name(item) when is_map(item) do
    case patch_map_get(item, "name", :name) do
      :absent -> {:ok, ""}
      v -> validate_utf8_no_ctrl(v, @max_node_name_bytes)
    end
  end

  @doc """
  Validate an optional boolean `active` flag (defaults to `true`).
  """
  @spec normalize_optional_active(map()) :: {:ok, boolean()} | {:error, :invalid_entry}
  def normalize_optional_active(item) when is_map(item) do
    case patch_map_get(item, "active", :active) do
      :absent -> {:ok, true}
      v when is_boolean(v) -> {:ok, v}
      _ -> {:error, :invalid_entry}
    end
  end

  @doc """
  Validate an optional UTF-8 `edit_scope_owner_sub` (<= 128 bytes, no ASCII control characters).
  """
  @spec normalize_optional_owner_sub(map()) :: {:ok, String.t()} | {:error, :invalid_entry}
  def normalize_optional_owner_sub(item) when is_map(item) do
    case patch_map_get(item, "edit_scope_owner_sub", :edit_scope_owner_sub) do
      :absent -> {:ok, ""}
      v -> validate_utf8_no_ctrl(v, @max_owner_sub_bytes)
    end
  end

  @doc """
  Validate a UTF-8 string with byte-length ceiling and no ASCII control chars (`< 0x20` or `0x7F`).
  """
  @spec validate_utf8_no_ctrl(term(), pos_integer()) ::
          {:ok, String.t()} | {:error, :invalid_entry}
  def validate_utf8_no_ctrl(v, max_bytes)
      when is_binary(v) and byte_size(v) <= max_bytes do
    if String.valid?(v) and not has_ascii_ctrl?(v) do
      {:ok, v}
    else
      {:error, :invalid_entry}
    end
  end

  def validate_utf8_no_ctrl(_, _), do: {:error, :invalid_entry}

  defp has_ascii_ctrl?(<<>>), do: false
  defp has_ascii_ctrl?(<<b, _rest::binary>>) when b < 0x20 or b == 0x7F, do: true
  defp has_ascii_ctrl?(<<_b, rest::binary>>), do: has_ascii_ctrl?(rest)

  defp normalize_created_node_entry(item) when is_map(item) do
    with {:ok, entity_id} <- parse_positive_u32(item, "entity_id", :entity_id),
         :ok <- reject_user_root_spawn_id(entity_id),
         :ok <- require_empty_blake3(item),
         {:ok, half_extent} <- normalize_half_extent(item),
         {:ok, flags} <- optional_spawn_u32(item, "flags", :flags, 0),
         {:ok, parent_entity_id} <-
           optional_spawn_u32(item, "parent_entity_id", :parent_entity_id, 0),
         :ok <- reject_user_root_parent_id(parent_entity_id),
         {:ok, pos} <- normalize_pos(item),
         {:ok, color} <- normalize_color(item),
         {:ok, scale} <- normalize_scale(item),
         {:ok, quat} <- normalize_quat(item),
         {:ok, name} <- normalize_optional_name(item),
         {:ok, active} <- normalize_optional_active(item),
         {:ok, owner_sub} <- normalize_optional_owner_sub(item) do
      {:ok,
       build_entry(
         %{
           entity_id: entity_id,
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
       )}
    end
  end

  defp normalize_created_node_entry(_), do: {:error, :invalid_entry}

  defp parse_positive_u32(item, str_key, atom_key) do
    case parse_patch_u32(item, str_key, atom_key) do
      {:ok, id} when id > 0 -> {:ok, id}
      _ -> {:error, :invalid_entry}
    end
  end

  defp reject_user_root_parent_id(0), do: :ok
  defp reject_user_root_parent_id(id), do: reject_user_root_spawn_id(id)

  defp require_empty_blake3(item) do
    case patch_map_get(item, "blake3", :blake3) do
      :absent -> :ok
      "" -> :ok
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_half_extent(item) do
    case patch_map_get(item, "half_extent", :half_extent) do
      :absent -> {:ok, 0.0}
      v when is_number(v) and v >= 0.0 -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_pos(item) do
    with {:ok, x} <- parse_number(item, "x", :x, 0.0),
         {:ok, y} <- parse_number(item, "y", :y, 1.5),
         {:ok, z} <- parse_number(item, "z", :z, 2.0) do
      {:ok, {x, y, z}}
    end
  end

  defp normalize_color(item) do
    with {:ok, r} <- parse_number(item, "r", :r, 0.85),
         {:ok, g} <- parse_number(item, "g", :g, 0.85),
         {:ok, b} <- parse_number(item, "b", :b, 0.9),
         {:ok, a} <- parse_number(item, "a", :a, 1.0) do
      {:ok, {r, g, b, a}}
    end
  end

  defp normalize_scale(item) do
    with {:ok, sx} <- parse_scale_axis(item, "sx", :sx),
         {:ok, sy} <- parse_scale_axis(item, "sy", :sy),
         {:ok, sz} <- parse_scale_axis(item, "sz", :sz) do
      {:ok, {sx, sy, sz}}
    end
  end

  defp parse_scale_axis(item, str_key, atom_key) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, 1.0}
      v when is_number(v) and v > 0.0 and v <= @scale_max -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_quat(item) do
    with {:ok, qx} <- parse_number(item, "qx", :qx, 0.0),
         {:ok, qy} <- parse_number(item, "qy", :qy, 0.0),
         {:ok, qz} <- parse_number(item, "qz", :qz, 0.0),
         {:ok, qw} <- parse_number(item, "qw", :qw, 1.0),
         true <- Enum.all?([qx, qy, qz, qw], &(abs(&1) <= 1.0e6)) do
      norm_sq = qx * qx + qy * qy + qz * qz + qw * qw
      if norm_sq > 1.0e-12, do: {:ok, {qx, qy, qz, qw}}, else: {:error, :invalid_entry}
    else
      false -> {:error, :invalid_entry}
      err -> err
    end
  end

  defp parse_number(item, str_key, atom_key, default) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, default}
      v when is_number(v) -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp build_entry(meta, {x, y, z}, {r, g, b, a}, {sx, sy, sz}, {qx, qy, qz, qw}) do
    %{
      "entity_id" => meta.entity_id,
      "blake3" => "",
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

  defp append_created_node(entry, {:ok, acc, present_ids}) do
    eid = entry["entity_id"]
    parent = entry["parent_entity_id"] || 0

    cond do
      MapSet.member?(present_ids, eid) ->
        {:halt, {:error, :invalid_entry}}

      parent != 0 and not MapSet.member?(present_ids, parent) ->
        {:halt, {:error, :invalid_entry}}

      true ->
        {:cont, {:ok, [entry | acc], MapSet.put(present_ids, eid)}}
    end
  end
end
