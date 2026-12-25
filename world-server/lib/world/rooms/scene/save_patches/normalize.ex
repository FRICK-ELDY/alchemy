defmodule World.Rooms.Scene.SavePatches.Normalize do
  @moduledoc """
  Pure validation and normalization of Save patch payloads (`parents`, `fields`,
  `spawns`, `duplicates`, `despawns`, `components`).

  Guarantees:
  - Fail-closed validation of types, ranges, hex strings, and user-root entity IDs
    without touching storage.
  - `StaticMesh.asset_uri` (`19`/`1900`), `Texture2D.asset_uri` (`38`/`3800`), and
    `AvatarRoot.asset_uri` (`46`/`4600`) component properties are canonicalized via
    `World.AssetUri`; volatile `AvatarWearer` (`47`) components are rejected fail-closed.
  - `asset_tickets` patch entries are normalized to `{blake3, spawn_ticket}` pairs (signature
    verification and single-use consumption stay in `World.Rooms.Scene.Save`).

  Non-guarantees: scene entry conflict checks, duplicate provenance verification,
  parent cycle detection, or SceneBudget byte-size enforcement.

  Internal implementation unit for `World.Rooms.Scene.SavePatches`.
  """

  import World.Rooms.Scene.SavePatches,
    only: [
      accumulate_normalized_patch: 3,
      finish_patch_acc: 1,
      optional_spawn_u32: 4,
      parse_patch_u32: 3,
      parse_u32_value: 1,
      patch_field: 4,
      patch_map_get: 3,
      reject_user_root_spawn_id: 1
    ]

  import World.Rooms.Scene.Storage,
    only: [
      entry_float: 4,
      normalize_mesh_entry: 1
    ]

  alias World.Rooms.Scene.SavePatches.CreatedNode
  alias World.Rooms.Scene.SavePatches.Duplicate

  # s-1104 / s-1148: volatile session component kinds (SceneInspector=29, ContextRadialRoot=30,
  # NodeBrowser=41, AvatarWearer=47) must never be persisted into canonical Room Save.
  @volatile_component_kinds [29, 30, 41, 47]
  @field_scale_max 1000.0
  @max_node_name_bytes 64
  @max_owner_sub_bytes 128

  @doc """
  Validate and normalize all Save patch groups from a raw map payload.
  """
  @spec normalize_save_patches(map()) :: {:ok, map()} | {:error, :invalid_entry}
  def normalize_save_patches(patches) when is_map(patches) do
    with {:ok, parents} <- normalize_parent_patches(patch_field(patches, "parents", :parents, [])),
         {:ok, fields} <- normalize_field_patches(patch_field(patches, "fields", :fields, [])),
         {:ok, spawns} <- normalize_spawn_patches(patch_field(patches, "spawns", :spawns, [])),
         {:ok, created_nodes} <-
           CreatedNode.normalize_created_node_patches(
             patch_field(patches, "created_nodes", :created_nodes, [])
           ),
         {:ok, duplicates} <-
           Duplicate.normalize_duplicate_patches(
             patch_field(patches, "duplicates", :duplicates, [])
           ),
         {:ok, despawns} <-
           normalize_despawn_patches(patch_field(patches, "despawns", :despawns, [])),
         {:ok, components} <-
           normalize_component_records(patch_field(patches, "components", :components, nil)),
         {:ok, asset_tickets} <-
           normalize_asset_ticket_patches(
             patch_field(patches, "asset_tickets", :asset_tickets, [])
           ) do
      {:ok,
       %{
         parents: parents,
         fields: fields,
         spawns: spawns,
         created_nodes: created_nodes,
         duplicates: duplicates,
         despawns: despawns,
         components: components,
         asset_tickets: asset_tickets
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
         kind not in @volatile_component_kinds and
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

  # s-814 / s-1102 / s-1148: fail-closed StaticMesh / Texture2D / AvatarRoot
  # asset_uri validation & canonicalization on Save.
  defp normalize_typed_component_prop(kind, key, hex) do
    if World.AssetUri.asset_uri_prop?(kind, key) do
      case World.AssetUri.normalize_asset_uri_prop_hex(hex) do
        {:ok, canonical_hex} -> {:ok, %{"prop_key" => key, "value_hex" => canonical_hex}}
        {:error, _} -> {:error, :invalid_entry}
      end
    else
      {:ok, %{"prop_key" => key, "value_hex" => hex}}
    end
  end

  @max_asset_ticket_patches 128
  @max_spawn_ticket_bytes 8192

  defp normalize_asset_ticket_patches(list)
       when is_list(list) and length(list) > @max_asset_ticket_patches,
       do: {:error, :invalid_entry}

  defp normalize_asset_ticket_patches(list) when is_list(list) do
    list
    |> Enum.reduce_while({:ok, {[], MapSet.new()}}, &accumulate_asset_ticket_patch/2)
    |> finalize_asset_ticket_patches()
  end

  defp normalize_asset_ticket_patches(_), do: {:error, :invalid_entry}

  defp accumulate_asset_ticket_patch(item, {:ok, {acc, seen}}) do
    case normalize_asset_ticket_patch(item) do
      {:ok, %{blake3: b} = patch} -> add_unique_asset_ticket_patch(patch, b, acc, seen)
      {:error, _} = err -> {:halt, err}
    end
  end

  defp add_unique_asset_ticket_patch(patch, b, acc, seen) do
    if MapSet.member?(seen, b) do
      {:halt, {:error, :invalid_entry}}
    else
      {:cont, {:ok, {[patch | acc], MapSet.put(seen, b)}}}
    end
  end

  defp finalize_asset_ticket_patches({:ok, {acc, _seen}}), do: {:ok, Enum.reverse(acc)}
  defp finalize_asset_ticket_patches({:error, _} = err), do: err

  defp normalize_asset_ticket_patch(item) when is_map(item) do
    blake3 = Map.get(item, "blake3") || Map.get(item, :blake3)
    ticket = Map.get(item, "spawn_ticket") || Map.get(item, :spawn_ticket)

    if is_binary(blake3) and byte_size(blake3) == 64 and
         Regex.match?(~r/\A[0-9a-fA-F]{64}\z/, blake3) and
         is_binary(ticket) and byte_size(ticket) <= @max_spawn_ticket_bytes do
      {:ok, %{blake3: String.downcase(blake3), spawn_ticket: ticket}}
    else
      {:error, :invalid_entry}
    end
  end

  defp normalize_asset_ticket_patch(_), do: {:error, :invalid_entry}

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
           optional_spawn_u32(item, "parent_entity_id", :parent_entity_id, 0),
         {:ok, name} <- CreatedNode.normalize_optional_name(item),
         {:ok, active} <- CreatedNode.normalize_optional_active(item),
         {:ok, owner_sub} <- CreatedNode.normalize_optional_owner_sub(item) do
      {:ok,
       base
       |> Map.put("entity_id", entity_id)
       |> Map.put("flags", flags)
       |> Map.put("parent_entity_id", parent_entity_id)
       |> Map.put("r", entry_float(item, "r", :r, base["r"]))
       |> Map.put("g", entry_float(item, "g", :g, base["g"]))
       |> Map.put("b", entry_float(item, "b", :b, base["b"]))
       |> Map.put("a", entry_float(item, "a", :a, base["a"]))
       |> Map.put("name", name)
       |> Map.put("active", active)
       |> Map.put("edit_scope_owner_sub", owner_sub)}
    end
  end

  defp normalize_save_spawn_entry(_), do: {:error, :invalid_entry}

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

  defp put_optional_field_keys(patch, item) do
    with {:ok, patch} <- maybe_put_patch_u32(patch, item, "flags", :flags),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "r", :r),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "g", :g),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "b", :b),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "a", :a),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "x", :x),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "y", :y),
         {:ok, patch} <- maybe_put_patch_float(patch, item, "z", :z),
         {:ok, patch} <- maybe_put_patch_quat(patch, item),
         {:ok, patch} <- maybe_put_patch_scale(patch, item, "sx", :sx),
         {:ok, patch} <- maybe_put_patch_scale(patch, item, "sy", :sy),
         {:ok, patch} <- maybe_put_patch_scale(patch, item, "sz", :sz),
         {:ok, patch} <- maybe_put_patch_utf8(patch, item, "name", :name, @max_node_name_bytes),
         {:ok, patch} <- maybe_put_patch_bool(patch, item, "active", :active),
         {:ok, patch} <-
           maybe_put_patch_utf8(
             patch,
             item,
             "edit_scope_owner_sub",
             :edit_scope_owner_sub,
             @max_owner_sub_bytes
           ) do
      maybe_put_patch_blake3(patch, item)
    end
  end

  defp maybe_put_patch_quat(patch, item) do
    raw = [
      patch_map_get(item, "qx", :qx),
      patch_map_get(item, "qy", :qy),
      patch_map_get(item, "qz", :qz),
      patch_map_get(item, "qw", :qw)
    ]

    cond do
      Enum.all?(raw, &(&1 == :absent)) ->
        {:ok, patch}

      Enum.all?(raw, &(is_number(&1) and abs(&1) <= 1.0e6)) ->
        [qx, qy, qz, qw] = Enum.map(raw, &(&1 * 1.0))
        norm_sq = qx * qx + qy * qy + qz * qz + qw * qw

        if norm_sq > 1.0e-12 do
          {:ok,
           patch
           |> Map.put(:qx, qx)
           |> Map.put(:qy, qy)
           |> Map.put(:qz, qz)
           |> Map.put(:qw, qw)}
        else
          {:error, :invalid_entry}
        end

      true ->
        {:error, :invalid_entry}
    end
  end

  defp maybe_put_patch_scale(patch, item, str_key, atom_key) do
    case patch_map_get(item, str_key, atom_key) do
      :absent ->
        {:ok, patch}

      v when is_number(v) and v > 0.0 and v <= @field_scale_max ->
        {:ok, Map.put(patch, atom_key, v * 1.0)}

      _ ->
        {:error, :invalid_entry}
    end
  end

  defp maybe_put_patch_utf8(patch, item, str_key, atom_key, max_bytes) do
    case patch_map_get(item, str_key, atom_key) do
      :absent ->
        {:ok, patch}

      v ->
        case CreatedNode.validate_utf8_no_ctrl(v, max_bytes) do
          {:ok, s} -> {:ok, Map.put(patch, atom_key, s)}
          {:error, _} -> {:error, :invalid_entry}
        end
    end
  end

  defp maybe_put_patch_bool(patch, item, str_key, atom_key) do
    case patch_map_get(item, str_key, atom_key) do
      :absent -> {:ok, patch}
      v when is_boolean(v) -> {:ok, Map.put(patch, atom_key, v)}
      _ -> {:error, :invalid_entry}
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
end
