defmodule World.Rooms.Scene.Storage do
  @moduledoc """
  Room scene revision packing, packed CAS SQL, and entry helpers.

  Guarantees:
  - `pack_revision/2` and `unpack_revision/1` enforce `< revision_stride` bounds so
    packed revisions stay monotonic within a `host_generation`.
  - `cas_set_scene/4`, `cas_set_overlay/4`, and `cas_set_scene_and_cleared_overlay/4`
    enforce optimistic packed CAS on both canonical and overlay revisions together
    with `World.SceneBudget` checks.
  - `require_overlay/1` never coerces corrupt overlay JSON or non-integer revisions to `0`.

  Non-guarantees: writer authorization, Save patch normalization, RippleEngine checks.

  Internal implementation unit for `World.Rooms.Scene`; external callers should use
  `World.Rooms` or `World.Rooms.Scene`.
  """

  import World.Rooms.Internal,
    only: [
      fetch_room: 2,
      storage_error: 2,
      empty_overlay: 0
    ]

  alias World.Rooms.Room

  @revision_stride World.Rooms.Internal.revision_stride()

  @doc """
  x009e / x0109: pack canonical + overlay revisions for host-facing scene JSON.

  Each component must be `< 1_000_000` (stride). Host-clear bump and canonical
  advance (overlay → 0) never decrease packed revision so client GenRev
  watermarks stay monotonic within a `host_generation`.
  """
  @spec pack_revision(non_neg_integer(), non_neg_integer()) ::
          {:ok, non_neg_integer()} | {:error, :invalid_revision}
  def pack_revision(canonical, overlay)
      when is_integer(canonical) and canonical >= 0 and canonical < @revision_stride and
             is_integer(overlay) and overlay >= 0 and overlay < @revision_stride do
    {:ok, canonical * @revision_stride + overlay}
  end

  def pack_revision(_, _), do: {:error, :invalid_revision}

  @doc "x009e: unpack host `expected_revision` into `{canonical, overlay}`."
  @spec unpack_revision(non_neg_integer()) ::
          {:ok, non_neg_integer(), non_neg_integer()} | {:error, :invalid_revision}
  def unpack_revision(packed) when is_integer(packed) and packed >= 0 do
    canonical = div(packed, @revision_stride)
    overlay = rem(packed, @revision_stride)

    if canonical < @revision_stride do
      {:ok, canonical, overlay}
    else
      {:error, :invalid_revision}
    end
  end

  def unpack_revision(_), do: {:error, :invalid_revision}

  @doc false
  @spec compose_room_scene(Room.t()) :: {:ok, map()} | {:error, :invalid_revision}
  def compose_room_scene(%Room{} = room) do
    scene = if is_map(room.scene), do: room.scene, else: %{}

    with {:ok, overlay} <- require_overlay(room.session_overlay),
         {:ok, canon_rev} <- scene_revision(scene),
         {:ok, overlay_rev} <- scene_revision(overlay),
         {:ok, packed} <- pack_revision(canon_rev, overlay_rev) do
      {:ok,
       %{
         "revision" => packed,
         "locomotion" => Map.get(scene, "locomotion") || Map.get(scene, :locomotion),
         "entries" =>
           Enum.map(scene_entries(scene) ++ scene_entries(overlay), &with_entry_defaults/1),
         "components" => scene_components(scene)
       }}
    else
      {:error, :invalid_scene_revision} -> {:error, :invalid_revision}
      {:error, :invalid_revision} = err -> err
    end
  end

  @doc false
  def scene_revision(scene) when is_map(scene) do
    case Map.get(scene, "revision") || Map.get(scene, :revision) do
      rev when is_integer(rev) and rev >= 0 -> {:ok, rev}
      _ -> {:error, :invalid_scene_revision}
    end
  end

  def scene_revision(_), do: {:error, :invalid_scene_revision}

  @doc false
  def match_expected_revision(current, expected) when current == expected, do: :ok
  def match_expected_revision(_, _), do: {:error, :scene_revision_conflict}

  @doc false
  def ensure_revision_headroom(expected)
      when is_integer(expected) and expected >= 0 and expected + 1 < @revision_stride,
      do: :ok

  def ensure_revision_headroom(_), do: {:error, :invalid_revision}

  # Optimistic packed CAS: both canonical and overlay revisions must match (x009e).
  # x00a2: SceneBudget on next canonical body + composed (canon∥overlay) entry cap.
  # x0109: canonical advance resets overlay revision to 0 via json_set (entries kept)
  # so packed GenRev stays monotonic (`pack(c+1,0) > pack(c,o)`) and stride ceiling
  # can recover without rewriting the whole overlay blob.
  @doc false
  def cas_set_scene(room_id, expected_canon, expected_overlay, next_scene)
      when is_binary(room_id) and is_integer(expected_canon) and is_integer(expected_overlay) and
             is_map(next_scene) do
    with {:ok, %Room{} = room} <- fetch_room(room_id, :cas_set_scene),
         {:ok, overlay} <- require_overlay(room.session_overlay),
         :ok <- World.SceneBudget.ensure_composed(next_scene, overlay),
         {:ok, encoded_scene} <- World.SceneBudget.encode_checked(next_scene) do
      sql = """
      UPDATE rooms
      SET scene = ?,
          session_overlay = json_set(session_overlay, '$.revision', 0),
          updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ?
        AND CAST(json_extract(scene, '$.revision') AS INTEGER) = ?
        AND CAST(json_extract(session_overlay, '$.revision') AS INTEGER) = ?
      """

      # Distinguish vanished room from lost CAS race.
      # If the row still exists we return conflict (409). That includes rare cases where
      # `json_extract` no longer matches after a concurrent corrupt write that slipped past
      # the early `scene_revision/1` check — host may 409-retry once, then hit
      # `:invalid_scene_revision` (500) on the next fetch. Acceptable; not treated as 404.
      cas_packed_update_result(
        World.Repo.query(sql, [encoded_scene, room_id, expected_canon, expected_overlay]),
        room_id,
        :cas_set_scene
      )
    end
  end

  @doc false
  def cas_set_overlay(room_id, expected_canon, expected_overlay, next_overlay)
      when is_binary(room_id) and is_integer(expected_canon) and is_integer(expected_overlay) and
             is_map(next_overlay) do
    with {:ok, %Room{} = room} <- fetch_room(room_id, :cas_set_overlay),
         :ok <- World.SceneBudget.ensure_composed(room.scene, next_overlay),
         {:ok, encoded} <- World.SceneBudget.encode_checked(next_overlay) do
      sql = """
      UPDATE rooms
      SET session_overlay = ?,
          updated_at = CURRENT_TIMESTAMP
      WHERE room_id = ?
        AND CAST(json_extract(scene, '$.revision') AS INTEGER) = ?
        AND CAST(json_extract(session_overlay, '$.revision') AS INTEGER) = ?
      """

      cas_packed_update_result(
        World.Repo.query(sql, [encoded, room_id, expected_canon, expected_overlay]),
        room_id,
        :cas_set_overlay
      )
    end
  end

  # x00b7 / x0109: pure SceneBudget check + JSON encoding for two-phase Save prepare.
  @doc false
  def encode_scene_and_cleared_overlay(next_scene) when is_map(next_scene) do
    cleared = empty_overlay()

    with :ok <- World.SceneBudget.ensure_composed(next_scene, cleared),
         {:ok, encoded_scene} <- World.SceneBudget.encode_checked(next_scene),
         {:ok, encoded_overlay} <- World.SceneBudget.encode_checked(cleared) do
      {:ok, encoded_scene, encoded_overlay}
    end
  end

  # x00b7 / x0109: canonical merge + overlay clear (rev → 0) in one packed CAS.
  @doc false
  def cas_set_scene_and_cleared_overlay(room_id, expected_canon, expected_overlay, next_scene)
      when is_binary(room_id) and is_integer(expected_canon) and is_integer(expected_overlay) and
             is_map(next_scene) do
    with {:ok, encoded_scene, encoded_overlay} <- encode_scene_and_cleared_overlay(next_scene) do
      cas_set_scene_and_cleared_overlay_encoded(
        room_id,
        expected_canon,
        expected_overlay,
        encoded_scene,
        encoded_overlay
      )
    end
  end

  @doc false
  def cas_set_scene_and_cleared_overlay_encoded(
        room_id,
        expected_canon,
        expected_overlay,
        encoded_scene,
        encoded_overlay
      )
      when is_binary(room_id) and is_integer(expected_canon) and is_integer(expected_overlay) and
             is_binary(encoded_scene) and is_binary(encoded_overlay) do
    sql = """
    UPDATE rooms
    SET scene = ?,
        session_overlay = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND CAST(json_extract(scene, '$.revision') AS INTEGER) = ?
      AND CAST(json_extract(session_overlay, '$.revision') AS INTEGER) = ?
    """

    cas_packed_update_result(
      World.Repo.query(sql, [
        encoded_scene,
        encoded_overlay,
        room_id,
        expected_canon,
        expected_overlay
      ]),
      room_id,
      :cas_set_scene_and_cleared_overlay
    )
  end

  @doc false
  def preserve_existing_components(next_scene, prev_scene) do
    case scene_components(prev_scene) do
      [] -> next_scene
      comps -> Map.put(next_scene, "components", comps)
    end
  end

  @doc false
  def scene_components(scene) when is_map(scene) do
    case Map.get(scene, "components") || Map.get(scene, :components) do
      list when is_list(list) -> list
      _ -> []
    end
  end

  # Shared by compose + mutation: never coerce corrupt revision / undecodable blob to 0.
  # `nil` only (fresh row) → empty overlay. Bad JSON / non-integer revision → `:invalid_revision`.
  @doc false
  def require_overlay(nil), do: {:ok, empty_overlay()}

  def require_overlay(overlay) when is_map(overlay) do
    case scene_revision(overlay) do
      {:ok, rev} ->
        {:ok, %{"revision" => rev, "entries" => scene_entries(overlay)}}

      {:error, :invalid_scene_revision} ->
        {:error, :invalid_revision}
    end
  end

  def require_overlay(bin) when is_binary(bin) do
    case Jason.decode(bin) do
      {:ok, map} when is_map(map) -> require_overlay(map)
      _ -> {:error, :invalid_revision}
    end
  end

  def require_overlay(_), do: {:error, :invalid_revision}

  @doc false
  def scene_entries(scene) when is_map(scene) do
    case Map.get(scene, "entries") || Map.get(scene, :entries) do
      list when is_list(list) -> list
      _ -> []
    end
  end

  def scene_entries(_), do: []

  @doc false
  def normalize_mesh_entry(entry) do
    blake3 = entry_string(entry, "blake3") || entry_string(entry, :blake3)

    cond do
      not is_binary(blake3) or byte_size(blake3) != 64 ->
        {:error, :invalid_entry}

      not Regex.match?(~r/^[0-9a-f]{64}$/, blake3) ->
        {:error, :invalid_entry}

      true ->
        {:ok,
         %{
           "blake3" => blake3,
           "x" => entry_float(entry, "x", :x, 0.0),
           "y" => entry_float(entry, "y", :y, 1.5),
           "z" => entry_float(entry, "z", :z, 2.0),
           "qx" => entry_float(entry, "qx", :qx, 0.0),
           "qy" => entry_float(entry, "qy", :qy, 0.0),
           "qz" => entry_float(entry, "qz", :qz, 0.0),
           "qw" => entry_float(entry, "qw", :qw, 1.0),
           "sx" => entry_float(entry, "sx", :sx, 1.0),
           "sy" => entry_float(entry, "sy", :sy, 1.0),
           "sz" => entry_float(entry, "sz", :sz, 1.0),
           "r" => entry_float(entry, "r", :r, 0.85),
           "g" => entry_float(entry, "g", :g, 0.85),
           "b" => entry_float(entry, "b", :b, 0.9),
           "a" => entry_float(entry, "a", :a, 1.0),
           "half_extent" => 0.0,
           "flags" => 0,
           "parent_entity_id" => 0
         }}
    end
  end

  # Same charset as `normalize_mesh_entry/1` append path (lowercase hex only).
  @doc false
  def mesh_blake3?(entry) when is_map(entry) do
    blake3 = entry_string(entry, "blake3") || entry_string(entry, :blake3)

    is_binary(blake3) and byte_size(blake3) == 64 and
      Regex.match?(~r/^[0-9a-f]{64}$/, blake3)
  end

  def mesh_blake3?(_), do: false

  @doc false
  def next_entity_id(entries) do
    max_content_id =
      entries
      |> Enum.map(&entry_entity_id/1)
      |> Enum.reject(&World.Protocol.user_root_band?/1)
      |> Enum.max(fn -> 0 end)

    # Prefer ids above demo boxes (10–18); never reuse.
    # If the candidate lands in the Presence user_root band, jump past it (x009b).
    candidate = max(max_content_id + 1, 100)

    if World.Protocol.user_root_band?(candidate) do
      World.Protocol.user_root_entity_after_band()
    else
      candidate
    end
  end

  @doc false
  def entry_entity_id(e) do
    case Map.get(e, "entity_id") || Map.get(e, :entity_id) do
      id when is_integer(id) and id >= 0 -> id
      id when is_binary(id) -> parse_nonneg_int(id)
      _ -> 0
    end
  end

  @doc false
  def entry_string(map, key) when is_map(map) do
    case Map.get(map, key) || Map.get(map, to_string(key)) do
      v when is_binary(v) -> v
      v when is_atom(v) -> Atom.to_string(v)
      v when is_integer(v) -> Integer.to_string(v)
      _ -> nil
    end
  end

  @doc false
  def entry_float(map, bin_key, atom_key, default) do
    case Map.get(map, bin_key) || Map.get(map, atom_key) do
      v when is_float(v) ->
        v

      v when is_integer(v) ->
        v * 1.0

      v when is_binary(v) ->
        case Float.parse(v) do
          {f, _} -> f
          :error -> default
        end

      _ ->
        default
    end
  end

  defp cas_packed_update_result({:ok, %{num_rows: 1}}, _room_id, _context), do: :ok

  defp cas_packed_update_result({:ok, %{num_rows: 0}}, room_id, context) do
    case fetch_room(room_id, context) do
      {:ok, _} -> {:error, :scene_revision_conflict}
      {:error, _} = err -> err
    end
  end

  defp cas_packed_update_result({:error, error}, _room_id, context),
    do: storage_error(error, context)

  defp with_entry_defaults(entry) when is_map(entry) do
    entry
    |> Map.put_new("name", "")
    |> Map.put_new("active", true)
    |> Map.put_new("edit_scope_owner_sub", "")
  end

  defp with_entry_defaults(entry), do: entry

  defp parse_nonneg_int(id) do
    case Integer.parse(id) do
      {n, ""} when n >= 0 -> n
      _ -> 0
    end
  end
end
