defmodule World.Rooms.Scene.SavePatches do
  @moduledoc """
  Pure normalization and application of Save patches (spawns, duplicates, despawns, parents, fields, components).

  Guarantees:
  - All patch payloads are validated and normalized without touching storage.
  - Parent reparenting rejects cycles (`:parent_cycle`) and dangling parents.
  - Duplicate patches verify source provenance against pre-despawn entries + authorized spawns.
  - User-root entity IDs are rejected from spawn/duplicate/despawn patch operations.

  Non-guarantees: database CAS, SceneBudget byte-size checks, RippleEngine ACL checks.

  Internal implementation unit for `World.Rooms.Scene.Save`; external callers should use
  `World.Rooms` or `World.Rooms.Scene`.
  """

  import World.Rooms.Scene.Storage,
    only: [
      entry_entity_id: 1,
      entry_float: 4,
      entry_string: 2,
      normalize_mesh_entry: 1
    ]

  defp patch_field(map, str_key, atom_key, default) do
    Map.get(map, str_key) || Map.get(map, atom_key) || default
  end

  @doc false
  def normalize_save_patches(patches) when is_map(patches) do
    with {:ok, parents} <- normalize_parent_patches(patch_field(patches, "parents", :parents, [])),
         {:ok, fields} <- normalize_field_patches(patch_field(patches, "fields", :fields, [])),
         {:ok, spawns} <- normalize_spawn_patches(patch_field(patches, "spawns", :spawns, [])),
         {:ok, duplicates} <-
           normalize_duplicate_patches(patch_field(patches, "duplicates", :duplicates, [])),
         {:ok, despawns} <-
           normalize_despawn_patches(patch_field(patches, "despawns", :despawns, [])),
         {:ok, components} <-
           normalize_component_records(patch_field(patches, "components", :components, nil)) do
      {:ok,
       %{
         parents: parents,
         fields: fields,
         spawns: spawns,
         duplicates: duplicates,
         despawns: despawns,
         components: components
       }}
    end
  end

  defp normalize_component_records(nil), do: {:ok, nil}

  defp normalize_component_records(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_component_record/1)
    end)
    |> finish_patch_acc()
  end

  defp normalize_component_records(_), do: {:error, :invalid_entry}

  defp normalize_component_record(item) when is_map(item) do
    cid = patch_field(item, "component_id", :component_id, nil)
    owner = patch_field(item, "owner_entity_id", :owner_entity_id, nil)
    kind = patch_field(item, "kind", :kind, nil)
    enabled = parse_component_enabled(item)
    props_raw = patch_field(item, "props", :props, [])

    with :ok <- validate_component_header(cid, owner, kind, enabled),
         {:ok, props} <- normalize_component_props(kind, props_raw) do
      {:ok,
       %{
         "component_id" => cid,
         "owner_entity_id" => owner,
         "kind" => kind,
         "enabled" => enabled,
         "props" => props
       }}
    else
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_component_record(_), do: {:error, :invalid_entry}

  defp parse_component_enabled(%{"enabled" => val}), do: val
  defp parse_component_enabled(%{enabled: val}), do: val
  defp parse_component_enabled(_), do: true

  defp validate_component_header(cid, owner, kind, enabled) do
    if pos_int_le?(cid, 0xFFFFFFFFFFFFFFFF) and
         pos_int_le?(owner, 0xFFFFFFFF) and
         pos_int_le?(kind, 0xFFFF) and
         is_boolean(enabled) do
      :ok
    else
      {:error, :invalid_entry}
    end
  end

  defp pos_int_le?(v, max), do: is_integer(v) and v > 0 and v <= max

  defp normalize_component_props(kind, list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_component_prop(kind, &1))
    end)
    |> finish_patch_acc()
  end

  defp normalize_component_props(_kind, _), do: {:error, :invalid_entry}

  defp normalize_component_prop(kind, item) when is_map(item) do
    key = Map.get(item, "prop_key") || Map.get(item, :prop_key)
    hex = Map.get(item, "value_hex") || Map.get(item, :value_hex)

    if is_integer(key) and key > 0 and key <= 0xFFFFFFFF and is_binary(hex) and
         rem(byte_size(hex), 2) == 0 and Regex.match?(~r/\A[0-9a-fA-F]*\z/, hex) do
      normalize_typed_component_prop(kind, key, String.downcase(hex))
    else
      {:error, :invalid_entry}
    end
  end

  defp normalize_component_prop(_kind, _), do: {:error, :invalid_entry}

  # s-814: fail-closed StaticMesh.asset_uri validation & canonicalization on Save.
  defp normalize_typed_component_prop(kind, key, hex) do
    if kind == World.AssetUri.kind_static_mesh() and
         key == World.AssetUri.prop_static_mesh_asset_uri() do
      case World.AssetUri.normalize_static_mesh_prop_hex(hex) do
        {:ok, canonical_hex} -> {:ok, %{"prop_key" => key, "value_hex" => canonical_hex}}
        {:error, _} -> {:error, :invalid_entry}
      end
    else
      {:ok, %{"prop_key" => key, "value_hex" => hex}}
    end
  end

  defp normalize_parent_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_parent_patch/1)
    end)
    |> finish_patch_acc()
  end

  defp normalize_parent_patches(_), do: {:error, :invalid_entry}

  defp normalize_parent_patch(item) when is_map(item) do
    with {:ok, entity_id} <- parse_patch_u32(item, "entity_id", :entity_id),
         {:ok, parent_entity_id} <-
           parse_patch_u32(item, "parent_entity_id", :parent_entity_id) do
      {:ok, %{entity_id: entity_id, parent_entity_id: parent_entity_id}}
    end
  end

  defp normalize_parent_patch(_), do: {:error, :invalid_entry}

  defp normalize_field_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_field_patch/1)
    end)
    |> finish_patch_acc()
  end

  defp normalize_field_patches(_), do: {:error, :invalid_entry}

  defp normalize_field_patch(item) when is_map(item) do
    with {:ok, entity_id} <- parse_patch_u32(item, "entity_id", :entity_id),
         {:ok, patch} <- put_optional_field_keys(%{entity_id: entity_id}, item) do
      if map_size(patch) == 1 do
        {:error, :invalid_entry}
      else
        {:ok, patch}
      end
    end
  end

  defp normalize_field_patch(_), do: {:error, :invalid_entry}

  # x00b9: host-allocated entity_id kept (no remap); collision → :invalid_entry at apply.
  defp normalize_spawn_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_save_spawn_entry/1)
    end)
    |> finish_patch_acc()
  end

  defp normalize_spawn_patches(_), do: {:error, :invalid_entry}

  defp normalize_save_spawn_entry(item) when is_map(item) do
    with {:ok, entity_id} <- parse_patch_u32(item, "entity_id", :entity_id),
         :ok <- reject_user_root_spawn_id(entity_id),
         {:ok, base} <- normalize_mesh_entry(item),
         {:ok, flags} <- optional_spawn_u32(item, "flags", :flags, 0),
         {:ok, parent_entity_id} <-
           optional_spawn_u32(item, "parent_entity_id", :parent_entity_id, 0) do
      {:ok,
       base
       |> Map.put("entity_id", entity_id)
       |> Map.put("flags", flags)
       |> Map.put("parent_entity_id", parent_entity_id)
       |> Map.put("r", entry_float(item, "r", :r, base["r"]))
       |> Map.put("g", entry_float(item, "g", :g, base["g"]))
       |> Map.put("b", entry_float(item, "b", :b, base["b"]))
       |> Map.put("a", entry_float(item, "a", :a, base["a"]))}
    end
  end

  defp normalize_save_spawn_entry(_), do: {:error, :invalid_entry}

  @doc false
  def reject_user_root_spawn_id(entity_id) do
    if World.Protocol.user_root_band?(entity_id) do
      {:error, :invalid_entry}
    else
      :ok
    end
  end

  defp optional_spawn_u32(item, str_key, atom_key, default) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, default}
      v -> parse_u32_value(v)
    end
  end

  # S12: in-room duplicate patches (box or existing room mesh). Provenance is verified
  # against existing room entries in `apply_save_duplicates/3` so arbitrary blake3
  # injection cannot bypass SpawnTicket.
  defp normalize_duplicate_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      accumulate_normalized_patch(item, acc, &normalize_save_duplicate_entry/1)
    end)
    |> finish_patch_acc()
  end

  defp normalize_duplicate_patches(_), do: {:error, :invalid_entry}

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
         {:ok, quat} <- normalize_duplicate_quat(item) do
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
               parent_entity_id: parent_entity_id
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
      "parent_entity_id" => meta.parent_entity_id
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

  @duplicate_scale_max 1000.0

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
         {:ok, qw} <- parse_duplicate_number(item, "qw", :qw, 1.0) do
      norm_sq = qx * qx + qy * qy + qz * qz + qw * qw
      if norm_sq > 1.0e-12, do: {:ok, {qx, qy, qz, qw}}, else: {:error, :invalid_entry}
    end
  end

  defp parse_duplicate_number(item, str_key, atom_key, default) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, default}
      v when is_number(v) -> {:ok, v * 1.0}
      _ -> {:error, :invalid_entry}
    end
  end

  defp normalize_despawn_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, []}, fn item, acc ->
      case normalize_despawn_id(item) do
        {:ok, eid} ->
          {:ok, ids} = acc
          {:cont, {:ok, [eid | ids]}}

        {:error, _} = err ->
          {:halt, err}
      end
    end)
    |> finish_patch_acc()
  end

  defp normalize_despawn_patches(_), do: {:error, :invalid_entry}

  defp normalize_despawn_id(v) when is_integer(v), do: parse_u32_value(v)

  defp normalize_despawn_id(item) when is_map(item) do
    parse_patch_u32(item, "entity_id", :entity_id)
  end

  defp normalize_despawn_id(_), do: {:error, :invalid_entry}

  @doc false
  def apply_save_spawns(entries, []), do: {:ok, entries}

  def apply_save_spawns(entries, spawns) when is_list(entries) and is_list(spawns) do
    # Prepend on reversed base → O(n); final reverse restores order.
    case Enum.reduce_while(spawns, {:ok, Enum.reverse(entries)}, &append_save_spawn/2) do
      {:ok, rev} -> {:ok, Enum.reverse(rev)}
      {:error, _} = err -> err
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

  # S12: append session-duplicated entries verified against pre-despawn room sources.
  @doc false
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

  @doc false
  def apply_save_despawns(entries, []), do: {:ok, entries}

  def apply_save_despawns(entries, despawns) when is_list(entries) and is_list(despawns) do
    Enum.reduce_while(despawns, {:ok, entries}, fn eid, {:ok, acc} ->
      case remove_mesh_entry_by_id(acc, eid) do
        {:ok, rest} -> {:cont, {:ok, rest}}
        {:error, _} = err -> {:halt, err}
      end
    end)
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

  defp accumulate_normalized_patch(item, {:ok, acc}, normalize_fun) do
    case normalize_fun.(item) do
      {:ok, patch} -> {:cont, {:ok, [patch | acc]}}
      {:error, _} = err -> {:halt, err}
    end
  end

  defp finish_patch_acc({:ok, acc}), do: {:ok, Enum.reverse(acc)}
  defp finish_patch_acc({:error, _} = err), do: err

  defp put_optional_field_keys(patch, item) do
    with {:ok, patch} <- maybe_put_patch_u32(patch, item, "flags", :flags),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "r", :r),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "g", :g),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "b", :b),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "a", :a) do
      maybe_put_patch_blake3(patch, item)
    end
  end

  # Present-but-invalid keys → `:invalid_entry` (do not silently drop).
  defp maybe_put_patch_u32(patch, item, str_key, atom_key) do
    case patch_map_get(item, str_key, atom_key) do
      :absent ->
        {:ok, patch}

      v ->
        case parse_u32_value(v) do
          {:ok, n} -> {:ok, Map.put(patch, atom_key, n)}
          {:error, _} -> {:error, :invalid_entry}
        end
    end
  end

  defp maybe_put_patch_float(patch, item, str_key, atom_key) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, patch}
      v when is_number(v) -> {:ok, Map.put(patch, atom_key, v * 1.0)}
      _ -> {:error, :invalid_entry}
    end
  end

  defp maybe_put_patch_blake3(patch, item) do
    case patch_map_get(item, "blake3", :blake3) do
      :absent ->
        {:ok, patch}

      blake3 when is_binary(blake3) and byte_size(blake3) == 64 ->
        lower = String.downcase(blake3)

        if Regex.match?(~r/^[0-9a-f]{64}$/, lower) do
          {:ok, Map.put(patch, :blake3, lower)}
        else
          {:error, :invalid_entry}
        end

      _ ->
        {:error, :invalid_entry}
    end
  end

  defp patch_map_get(item, str_key, atom_key) when is_map(item) do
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

  defp parse_patch_u32(item, str_key, atom_key) do
    case Map.get(item, str_key) || Map.get(item, atom_key) do
      nil -> {:error, :invalid_entry}
      v -> parse_u32_value(v)
    end
  end

  defp parse_u32_value(v) when is_integer(v) and v >= 0 and v <= 0xFFFFFFFF, do: {:ok, v}
  defp parse_u32_value(_), do: {:error, :invalid_entry}

  @doc false
  def apply_save_patches(entries, parents, fields) when is_list(entries) do
    with {:ok, after_parents} <- apply_parent_patches(entries, parents),
         {:ok, after_fields} <- apply_field_patches(after_parents, fields),
         :ok <- reject_parent_cycles(after_fields) do
      {:ok, after_fields}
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

  defp entry_entity_id_eq?(entry, entity_id) when is_map(entry) do
    case Map.get(entry, "entity_id") || Map.get(entry, :entity_id) do
      ^entity_id -> true
      _ -> false
    end
  end

  defp entry_entity_id_eq?(_, _), do: false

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
