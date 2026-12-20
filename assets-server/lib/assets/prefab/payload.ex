defmodule Assets.Prefab.Payload do
  @moduledoc """
  Prefab logical Tree schema and validation (x005e).

  A Prefab is a logical Tree of child references. Each child has:
  - local_id: stable identifier within this Prefab (non-empty string)
  - blake3: 64-char hex hash of the child blob (mesh etc.)
  - trs: optional Transform {translation[3], rotation[4], scale[3]} (all finite floats)

  The payload is stored as JSON in CAS (uploader gets owned BlobGrant).
  Future (x0062): VcsTree has the same logical structure — Assets.Prefab.Payload.from_json/1
  decodes both. Schema v2 subtree validation lives in `Assets.Prefab.Payload.Subtree`.

  Guarantees: from_json/1 rejects non-finite TRS, wrong schema_version, missing blake3,
  duplicate `local_id` (x00c9 — VCS merge unit).
  Non-guarantees: child mesh existence; semantic TRS normalisation; VcsTree diff;
  **byte-order sorted `local_id`** required by the Rust codec — Payload only
  enforces uniqueness; `Assets.Vcs.promote_prefab/2` sorts before Port encode.
  Passing Payload validation alone does **not** mean “VCS-ingest ready” without that sort.
  """

  alias Assets.Prefab.Payload.Subtree

  @schema_version_v1 1
  @schema_version_v2 2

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
         {:ok, validated_subtree} <- Subtree.validate_subtree(subtree, validated_children) do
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
  # Shared TRS/numeric primitives (used by `Assets.Prefab.Payload.Subtree`)
  # ---------------------------------------------------------------------------

  @doc false
  @spec validate_trs_optional(term()) :: :ok | {:error, :non_finite_trs | :invalid_trs_shape}
  def validate_trs_optional(nil), do: :ok

  def validate_trs_optional(%{"translation" => t, "rotation" => r, "scale" => s})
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

  def validate_trs_optional(_), do: {:error, :invalid_trs_shape}

  @doc false
  @spec finite_numeric?(term()) :: boolean()
  # Integer values are always finite.
  def finite_numeric?(v) when is_integer(v), do: true

  # v - v is 0.0 for finite floats; NaN for NaN (NaN-NaN=NaN); NaN for ±Inf (Inf-Inf=NaN).
  # credo:disable-for-next-line Credo.Check.Warning.OperationOnSameValues
  def finite_numeric?(v) when is_float(v), do: v - v == 0.0
  def finite_numeric?(_), do: false

  @doc false
  @spec to_float(number()) :: float()
  def to_float(v) when is_integer(v), do: v * 1.0
  def to_float(v) when is_float(v), do: v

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

  defp normalize_trs(nil), do: nil

  defp normalize_trs(%{"translation" => t, "rotation" => r, "scale" => s}) do
    %{
      translation: Enum.map(t, &to_float/1),
      rotation: Enum.map(r, &to_float/1),
      scale: Enum.map(s, &to_float/1)
    }
  end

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
end
