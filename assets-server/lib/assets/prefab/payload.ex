defmodule Assets.Prefab.Payload do
  @moduledoc """
  Prefab logical Tree schema and validation (x005e).

  A Prefab is a logical Tree of child references. Each child has:
  - local_id: stable identifier within this Prefab (non-empty string)
  - blake3: 64-char hex hash of the child blob (mesh etc.)
  - trs: optional Transform {translation[3], rotation[4], scale[3]} (all finite floats)

  The payload is stored as JSON in CAS (uploader gets owned BlobGrant).
  Future (x0062): VcsTree has the same logical structure — Assets.Prefab.Payload.from_json/1
  decodes both.

  Guarantees: from_json/1 rejects non-finite TRS, wrong schema_version, missing blake3,
  duplicate `local_id` (x00c9 — VCS merge unit).
  Non-guarantees: child mesh existence; semantic TRS normalisation; VcsTree diff;
  **byte-order sorted `local_id`** required by the Rust codec — Payload only
  enforces uniqueness; `Assets.Vcs.promote_prefab/2` sorts before Port encode.
  Passing Payload validation alone does **not** mean “VCS-ingest ready” without that sort.
  """

  @schema_version_v1 1
  @schema_version_v2 2
  @max_subtree_nodes 64
  @max_subtree_components 256
  @max_subtree_props 32
  @blake3_prop_key 3
  @max_entity_id 4_294_967_294
  @max_u32 4_294_967_295
  @max_u64 18_446_744_073_709_551_615
  @max_prop_raw_bytes 1024
  @max_scale 1000.0

  @enforce_keys [:schema_version, :children]
  defstruct [:schema_version, :children, :subtree]

  @type trs :: %{
          translation: [float()],
          rotation: [float()],
          scale: [float()]
        }

  @type child :: %{
          local_id: String.t(),
          blake3: String.t(),
          trs: trs() | nil
        }

  @type t :: %__MODULE__{
          schema_version: pos_integer(),
          children: [child()],
          subtree: map() | nil
        }

  @doc """
  Serialize Payload struct to JSON binary for CAS storage.
  """
  @spec to_json(t()) :: {:ok, binary()} | {:error, term()}
  def to_json(%__MODULE__{schema_version: @schema_version_v1} = payload) do
    Jason.encode(%{
      schema_version: payload.schema_version,
      children: Enum.map(payload.children, &encode_child/1)
    })
  end

  def to_json(%__MODULE__{schema_version: @schema_version_v2} = payload) do
    Jason.encode(%{
      schema_version: payload.schema_version,
      children: Enum.map(payload.children, &encode_child/1),
      subtree: payload.subtree
    })
  end

  @doc """
  Deserialize and validate from JSON binary. Returns {:error, reason} for any invalid input.
  """
  @spec from_json(binary()) :: {:ok, t()} | {:error, term()}
  def from_json(json) when is_binary(json) do
    with {:ok, map} <- Jason.decode(json) do
      validate(map)
    end
  end

  @doc """
  Build a Payload struct directly (for tests or programmatic use).
  Validates the struct on creation.
  """
  @spec new(pos_integer(), [child()], map() | nil) :: {:ok, t()} | {:error, term()}
  def new(schema_version, children, subtree \\ nil)

  def new(schema_version, children, nil)
      when is_integer(schema_version) and is_list(children) do
    validate(%{
      "schema_version" => schema_version,
      "children" => Enum.map(children, &child_to_map/1)
    })
  end

  def new(schema_version, children, subtree)
      when is_integer(schema_version) and is_list(children) and is_map(subtree) do
    validate(%{
      "schema_version" => schema_version,
      "children" => Enum.map(children, &child_to_map/1),
      "subtree" => subtree
    })
  end

  @doc """
  Validate a decoded JSON map into a Payload struct.
  """
  @spec validate(map()) :: {:ok, t()} | {:error, term()}
  def validate(%{"schema_version" => @schema_version_v1, "children" => children})
      when is_list(children) do
    with {:ok, validated_children} <- validate_children(children) do
      {:ok, %__MODULE__{schema_version: @schema_version_v1, children: validated_children}}
    end
  end

  def validate(%{
        "schema_version" => @schema_version_v2,
        "children" => children,
        "subtree" => subtree
      })
      when is_list(children) and is_map(subtree) do
    with {:ok, validated_children} <- validate_children(children),
         {:ok, validated_subtree} <- validate_subtree(subtree, validated_children) do
      {:ok,
       %__MODULE__{
         schema_version: @schema_version_v2,
         children: validated_children,
         subtree: validated_subtree
       }}
    end
  end

  def validate(%{"schema_version" => v})
      when is_integer(v) and v not in [@schema_version_v1, @schema_version_v2] do
    {:error, {:unsupported_schema_version, v}}
  end

  def validate(_), do: {:error, :invalid_payload_shape}

  # ---------------------------------------------------------------------------
  # Private
  # ---------------------------------------------------------------------------

  defp validate_children(children) do
    children
    |> Enum.with_index()
    |> Enum.reduce_while({:ok, []}, fn {child, idx}, {:ok, acc} ->
      case validate_child(child) do
        {:ok, c} -> {:cont, {:ok, [c | acc]}}
        {:error, reason} -> {:halt, {:error, {:invalid_child, idx, reason}}}
      end
    end)
    |> case do
      {:ok, reversed} ->
        validated = Enum.reverse(reversed)

        case assert_unique_local_ids(validated) do
          :ok -> {:ok, validated}
          err -> err
        end

      err ->
        err
    end
  end

  defp assert_unique_local_ids(children) do
    ids = Enum.map(children, & &1.local_id)

    if length(ids) == length(Enum.uniq(ids)) do
      :ok
    else
      {:error, :duplicate_local_id}
    end
  end

  defp validate_child(%{"local_id" => local_id, "blake3" => blake3} = child)
       when is_binary(local_id) and byte_size(local_id) > 0 and
              is_binary(blake3) and byte_size(blake3) == 64 do
    trs_raw = Map.get(child, "trs")

    with :ok <- validate_trs_optional(trs_raw) do
      {:ok, %{local_id: local_id, blake3: blake3, trs: normalize_trs(trs_raw)}}
    end
  end

  defp validate_child(_), do: {:error, :invalid_child_shape}

  defp validate_trs_optional(nil), do: :ok

  defp validate_trs_optional(%{"translation" => t, "rotation" => r, "scale" => s})
       when is_list(t) and length(t) == 3 and
              is_list(r) and length(r) == 4 and
              is_list(s) and length(s) == 3 do
    all_floats = t ++ r ++ s

    if Enum.all?(all_floats, &finite_numeric?/1) do
      :ok
    else
      {:error, :non_finite_trs}
    end
  end

  defp validate_trs_optional(_), do: {:error, :invalid_trs_shape}

  # Integer values are always finite.
  defp finite_numeric?(v) when is_integer(v), do: true

  # v - v is 0.0 for finite floats; NaN for NaN (NaN-NaN=NaN); NaN for ±Inf (Inf-Inf=NaN).
  # credo:disable-for-next-line Credo.Check.Warning.OperationOnSameValues
  defp finite_numeric?(v) when is_float(v), do: v - v == 0.0
  defp finite_numeric?(_), do: false

  defp normalize_trs(nil), do: nil

  defp normalize_trs(%{"translation" => t, "rotation" => r, "scale" => s}) do
    %{
      translation: Enum.map(t, &to_float/1),
      rotation: Enum.map(r, &to_float/1),
      scale: Enum.map(s, &to_float/1)
    }
  end

  defp to_float(v) when is_integer(v), do: v * 1.0
  defp to_float(v) when is_float(v), do: v

  defp encode_child(%{local_id: lid, blake3: b3, trs: nil}) do
    %{local_id: lid, blake3: b3}
  end

  defp encode_child(%{local_id: lid, blake3: b3, trs: %{} = trs}) do
    %{local_id: lid, blake3: b3, trs: encode_trs(trs)}
  end

  defp encode_trs(%{translation: t, rotation: r, scale: s}) do
    %{translation: t, rotation: r, scale: s}
  end

  defp child_to_map(%{local_id: lid, blake3: b3, trs: nil}) do
    %{"local_id" => lid, "blake3" => b3}
  end

  defp child_to_map(%{local_id: lid, blake3: b3, trs: %{translation: t, rotation: r, scale: s}}) do
    %{
      "local_id" => lid,
      "blake3" => b3,
      "trs" => %{"translation" => t, "rotation" => r, "scale" => s}
    }
  end

  # Incomplete / unexpected child shape → validate_child/1 → {:invalid_child, idx, :invalid_child_shape}.
  defp child_to_map(_), do: %{}

  # ---------------------------------------------------------------------------
  # Schema v2 subtree validation (S13)
  # ---------------------------------------------------------------------------

  defp validate_subtree(
         %{
           "root_entity_id" => root_id,
           "nodes" => nodes,
           "components" => components
         },
         validated_children
       )
       when is_integer(root_id) and root_id > 0 and root_id <= @max_entity_id and
              is_list(nodes) and is_list(components) do
    with :ok <- check_subtree_counts(nodes, components),
         {:ok, norm_nodes, node_ids, node_blake3s} <- validate_subtree_nodes(nodes, root_id),
         {:ok, norm_comps, comp_blake3s} <- validate_subtree_components(components, node_ids),
         all_blake3s = MapSet.union(node_blake3s, comp_blake3s),
         :ok <- assert_subtree_blake3s_declared_in_children(all_blake3s, validated_children) do
      {:ok,
       %{
         "root_entity_id" => root_id,
         "nodes" => norm_nodes,
         "components" => norm_comps
       }}
    end
  end

  defp validate_subtree(_, _), do: {:error, :invalid_subtree_shape}

  defp check_subtree_counts(nodes, components) do
    cond do
      nodes == [] -> {:error, :empty_subtree_nodes}
      length(nodes) > @max_subtree_nodes -> {:error, :subtree_nodes_exceeded}
      length(components) > @max_subtree_components -> {:error, :subtree_components_exceeded}
      true -> :ok
    end
  end

  defp validate_subtree_nodes(nodes, root_id) do
    nodes
    |> Enum.reduce_while({:ok, [], MapSet.new(), %{}, MapSet.new()}, &reduce_subtree_node/2)
    |> finish_subtree_nodes(root_id)
  end

  defp reduce_subtree_node(node, {:ok, acc, ids, parents, b3s}) do
    case validate_subtree_node(node) do
      {:ok, norm, eid, parent, node_b3s} ->
        accumulate_subtree_node(norm, eid, parent, node_b3s, acc, ids, parents, b3s)

      {:error, _} = err ->
        {:halt, err}
    end
  end

  defp accumulate_subtree_node(norm, eid, parent, node_b3s, acc, ids, parents, b3s) do
    if MapSet.member?(ids, eid) do
      {:halt, {:error, :duplicate_subtree_node_id}}
    else
      next_b3s = MapSet.union(b3s, node_b3s)
      next_parents = Map.put(parents, eid, parent)
      {:cont, {:ok, [norm | acc], MapSet.put(ids, eid), next_parents, next_b3s}}
    end
  end

  defp finish_subtree_nodes({:ok, rev_nodes, ids, parents, b3s}, root_id) do
    with :ok <- check_subtree_root_and_parents(ids, parents, root_id) do
      {:ok, Enum.reverse(rev_nodes), ids, b3s}
    end
  end

  defp finish_subtree_nodes(err, _root_id), do: err

  defp check_subtree_root_and_parents(ids, parents, root_id) do
    cond do
      not MapSet.member?(ids, root_id) -> {:error, :missing_subtree_root}
      Map.get(parents, root_id) != nil -> {:error, :invalid_subtree_root_parent}
      true -> check_subtree_acyclic(ids, parents, root_id)
    end
  end

  defp check_subtree_acyclic(ids, parents, root_id) do
    max_steps = MapSet.size(ids)

    Enum.reduce_while(ids, :ok, fn id, :ok ->
      case walk_to_subtree_root(id, parents, root_id, max_steps) do
        :ok -> {:cont, :ok}
        {:error, _} = err -> {:halt, err}
      end
    end)
  end

  defp walk_to_subtree_root(id, _parents, root_id, _steps) when id == root_id, do: :ok
  defp walk_to_subtree_root(_id, _parents, _root_id, 0), do: {:error, :subtree_parent_cycle}

  defp walk_to_subtree_root(id, parents, root_id, steps) do
    case Map.get(parents, id) do
      nil ->
        {:error, :invalid_subtree_parent}

      p when p == id ->
        {:error, :subtree_parent_cycle}

      p ->
        if Map.has_key?(parents, p) do
          walk_to_subtree_root(p, parents, root_id, steps - 1)
        else
          {:error, :unknown_subtree_parent}
        end
    end
  end

  defp validate_subtree_node(%{"entity_id" => eid, "trs" => trs, "props" => props} = node)
       when is_integer(eid) and eid > 0 and eid <= @max_entity_id and is_map(trs) and
              is_list(props) do
    parent = Map.get(node, "parent")
    blake3 = Map.get(node, "blake3")

    with :ok <- validate_optional_parent_id(parent),
         :ok <- validate_trs_optional(trs),
         :ok <- validate_subtree_trs_bounds(trs),
         {:ok, norm_props, prop_b3, prop_b3s} <- validate_subtree_props(props),
         {:ok, norm_b3} <- validate_optional_node_blake3(blake3, prop_b3) do
      all_node_b3s =
        if is_binary(norm_b3), do: MapSet.put(prop_b3s, norm_b3), else: prop_b3s

      norm =
        %{
          "entity_id" => eid,
          "parent" => parent,
          "trs" => normalize_trs_string_keys(trs),
          "props" => norm_props
        }
        |> maybe_put_blake3(norm_b3)

      {:ok, norm, eid, parent, all_node_b3s}
    end
  end

  defp validate_subtree_node(_), do: {:error, :invalid_subtree_node}

  defp validate_optional_parent_id(nil), do: :ok

  defp validate_optional_parent_id(id)
       when is_integer(id) and id > 0 and id <= @max_entity_id,
       do: :ok

  defp validate_optional_parent_id(_), do: {:error, :invalid_subtree_parent}

  defp validate_subtree_trs_bounds(%{"rotation" => rot, "scale" => scale})
       when length(rot) == 4 and length(scale) == 3 do
    if valid_nonzero_rot?(rot) and valid_scale_bounds?(scale) do
      :ok
    else
      {:error, :invalid_trs_shape}
    end
  end

  defp validate_subtree_trs_bounds(_), do: {:error, :invalid_trs_shape}

  defp valid_nonzero_rot?([qx, qy, qz, qw]) do
    Enum.all?([qx, qy, qz, qw], &is_number/1) and
      qx * qx + qy * qy + qz * qz + qw * qw > 1.0e-12
  end

  defp valid_scale_bounds?(scale) do
    Enum.all?(scale, fn v -> is_number(v) and v > 0 and v <= @max_scale end)
  end

  defp normalize_trs_string_keys(%{"translation" => t, "rotation" => r, "scale" => s}) do
    %{
      "translation" => Enum.map(t, &to_float/1),
      "rotation" => Enum.map(r, &to_float/1),
      "scale" => Enum.map(s, &to_float/1)
    }
  end

  defp validate_optional_node_blake3(nil, nil), do: {:ok, nil}
  defp validate_optional_node_blake3("", nil), do: {:ok, nil}

  defp validate_optional_node_blake3(b3, prop_b3) when is_binary(b3) and byte_size(b3) == 64 do
    down = String.downcase(b3)

    cond do
      not valid_hex64?(down) -> {:error, :invalid_subtree_blake3}
      is_binary(prop_b3) and prop_b3 != down -> {:error, :mismatched_subtree_blake3}
      true -> {:ok, down}
    end
  end

  defp validate_optional_node_blake3(_, _), do: {:error, :invalid_subtree_blake3}

  defp maybe_put_blake3(map, nil), do: map
  defp maybe_put_blake3(map, b3), do: Map.put(map, "blake3", b3)

  defp valid_hex64?(str) do
    byte_size(str) == 64 and Regex.match?(~r/^[0-9a-f]{64}$/, str)
  end

  defp assert_subtree_blake3s_declared_in_children(subtree_b3s, validated_children) do
    child_b3s =
      validated_children
      |> Enum.map(&String.downcase(&1.blake3))
      |> MapSet.new()

    if MapSet.subset?(subtree_b3s, child_b3s) do
      :ok
    else
      {:error, :undeclared_subtree_blake3}
    end
  end

  defp validate_subtree_components(components, node_ids) do
    components
    |> Enum.reduce_while(
      {:ok, [], MapSet.new(), MapSet.new()},
      &reduce_subtree_component(&1, &2, node_ids)
    )
    |> case do
      {:ok, rev, _cids, b3s} -> {:ok, Enum.reverse(rev), b3s}
      err -> err
    end
  end

  defp reduce_subtree_component(comp, {:ok, acc, cids, b3s}, node_ids) do
    case validate_subtree_component(comp, node_ids) do
      {:ok, norm, cid, comp_b3s} ->
        accumulate_subtree_component(norm, cid, comp_b3s, acc, cids, b3s)

      {:error, _} = err ->
        {:halt, err}
    end
  end

  defp accumulate_subtree_component(norm, cid, comp_b3s, acc, cids, b3s) do
    if MapSet.member?(cids, cid) do
      {:halt, {:error, :duplicate_subtree_component_id}}
    else
      {:cont, {:ok, [norm | acc], MapSet.put(cids, cid), MapSet.union(b3s, comp_b3s)}}
    end
  end

  defp validate_subtree_component(
         %{
           "component_id" => cid,
           "owner" => owner,
           "kind" => kind,
           "enabled" => enabled,
           "props" => props
         },
         node_ids
       ) do
    with :ok <- check_component_header(cid, owner, kind, enabled, props),
         :ok <- check_component_owner(owner, node_ids),
         {:ok, norm_props, _prop_b3, prop_b3s} <- validate_subtree_props(props) do
      {:ok,
       %{
         "component_id" => cid,
         "owner" => owner,
         "kind" => kind,
         "enabled" => enabled,
         "props" => norm_props
       }, cid, prop_b3s}
    end
  end

  defp validate_subtree_component(_, _), do: {:error, :invalid_subtree_component}

  defp check_component_header(cid, owner, kind, enabled, props) do
    if valid_u64_pos?(cid) and valid_entity_id?(owner) and kind in [1, 2] and
         is_boolean(enabled) and is_list(props) do
      :ok
    else
      {:error, :invalid_subtree_component}
    end
  end

  defp valid_u64_pos?(v), do: is_integer(v) and v > 0 and v <= @max_u64
  defp valid_entity_id?(v), do: is_integer(v) and v > 0 and v <= @max_entity_id

  defp check_component_owner(owner, node_ids) do
    if MapSet.member?(node_ids, owner), do: :ok, else: {:error, :unknown_component_owner}
  end

  defp validate_subtree_props(props) when length(props) > @max_subtree_props do
    {:error, :subtree_props_exceeded}
  end

  defp validate_subtree_props(props) do
    props
    |> Enum.reduce_while({:ok, [], MapSet.new(), nil, MapSet.new()}, &reduce_subtree_prop/2)
    |> case do
      {:ok, rev, _seen_keys, node_prop_b3, all_b3s} ->
        {:ok, Enum.reverse(rev), node_prop_b3, all_b3s}

      err ->
        err
    end
  end

  defp reduce_subtree_prop(prop, {:ok, acc, seen_keys, node_prop_b3, all_b3s}) do
    case validate_subtree_prop(prop) do
      {:ok, norm, k, is_node_b3, maybe_b3} ->
        accumulate_subtree_prop(
          norm,
          k,
          is_node_b3,
          maybe_b3,
          acc,
          seen_keys,
          node_prop_b3,
          all_b3s
        )

      {:error, _} = err ->
        {:halt, err}
    end
  end

  defp accumulate_subtree_prop(
         norm,
         k,
         is_node_b3,
         maybe_b3,
         acc,
         seen_keys,
         node_prop_b3,
         all_b3s
       ) do
    if MapSet.member?(seen_keys, k) do
      {:halt, {:error, :duplicate_subtree_prop_key}}
    else
      next_node_b3 = if is_node_b3, do: maybe_b3, else: node_prop_b3
      next_all_b3s = if is_binary(maybe_b3), do: MapSet.put(all_b3s, maybe_b3), else: all_b3s
      {:cont, {:ok, [norm | acc], MapSet.put(seen_keys, k), next_node_b3, next_all_b3s}}
    end
  end

  defp validate_subtree_prop(%{"prop_key" => k, "type" => type, "value" => val})
       when is_integer(k) and k >= 0 and k <= @max_u32 and is_binary(type) do
    case validate_prop_typed_value(k, type, val) do
      {:ok, norm_val, is_node_b3, maybe_b3} ->
        {:ok, %{"prop_key" => k, "type" => type, "value" => norm_val}, k, is_node_b3, maybe_b3}

      {:error, _} = err ->
        err
    end
  end

  defp validate_subtree_prop(_), do: {:error, :invalid_subtree_prop}

  defp validate_prop_typed_value(_k, "bool", v) when is_boolean(v),
    do: {:ok, v, false, nil}

  defp validate_prop_typed_value(_k, "u32", v)
       when is_integer(v) and v >= 0 and v <= @max_u32,
       do: {:ok, v, false, nil}

  defp validate_prop_typed_value(_k, "f32", v) when is_number(v) do
    if finite_numeric?(v),
      do: {:ok, to_float(v), false, nil},
      else: {:error, :non_finite_prop}
  end

  defp validate_prop_typed_value(_k, "f32x3", [a, b, c]) do
    if Enum.all?([a, b, c], &finite_numeric?/1),
      do: {:ok, Enum.map([a, b, c], &to_float/1), false, nil},
      else: {:error, :non_finite_prop}
  end

  defp validate_prop_typed_value(_k, "f32x4", [a, b, c, d]) do
    if Enum.all?([a, b, c, d], &finite_numeric?/1),
      do: {:ok, Enum.map([a, b, c, d], &to_float/1), false, nil},
      else: {:error, :non_finite_prop}
  end

  defp validate_prop_typed_value(k, "bytes", v) when is_binary(v) and byte_size(v) <= 2048 do
    case Base.decode64(v) do
      {:ok, raw} when byte_size(raw) <= @max_prop_raw_bytes ->
        validate_decoded_bytes_prop(k, v, raw)

      {:ok, _} ->
        {:error, :subtree_prop_bytes_exceeded}

      :error ->
        {:error, :invalid_subtree_prop}
    end
  end

  defp validate_prop_typed_value(k, "blake3", v) when is_binary(v) do
    down = String.downcase(v)

    if valid_hex64?(down),
      do: {:ok, down, k == @blake3_prop_key, down},
      else: {:error, :invalid_subtree_prop}
  end

  defp validate_prop_typed_value(_k, "entity_ref", v)
       when is_integer(v) and v >= 0 and v <= @max_entity_id,
       do: {:ok, v, false, nil}

  defp validate_prop_typed_value(_k, "component_ref", v)
       when is_integer(v) and v >= 0 and v <= @max_u64,
       do: {:ok, v, false, nil}

  defp validate_prop_typed_value(_, _, _), do: {:error, :invalid_subtree_prop}

  defp validate_decoded_bytes_prop(@blake3_prop_key, v, raw) do
    down = String.downcase(raw)

    if valid_hex64?(down) do
      {:ok, v, true, down}
    else
      {:error, :invalid_subtree_blake3}
    end
  end

  defp validate_decoded_bytes_prop(_k, v, _raw), do: {:ok, v, false, nil}
end
