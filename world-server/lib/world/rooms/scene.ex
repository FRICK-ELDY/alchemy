defmodule World.Rooms.Scene do
  @moduledoc """
  Room scene definition: canonical scene + session overlay packed CAS (x00d6 split from `World.Rooms`).

  Guarantees: `append_scene_entry/4` / `delete_scene_entry/4` / overlay mutators /
  `save_overlay_to_canonical/3,4,5` are **atomic packed CAS** (`expected_canonical` +
  `expected_overlay`) with SceneBudget enforcement (x00a2). Overlay-only mutators
  bump overlay revision; **canonical advance** (save / scene CAS) resets overlay
  revision to **0** (x0109; save also clears entries). Empty overlay + empty patches
  Save stays idempotent (x00b7) — stride-ceiling recovery then needs scene CAS or a
  non-empty Save, not an empty Save short-circuit.
  **Canonical writer authorization is the caller's responsibility** (`World.Rooms.ensure_active_host/2`
  and `World.Rooms.ensure_scene_writer/2`). Save additionally calls
  `World.Verifier.verify_ripple/3` (`:save`) with `actor_sub` (5th arg / meta) for
  owner-only canonical despawn ACL (P1-2).

  Non-guarantees: host lease / role checks, Room key rotation, catalog listing.

  Implementation units:
  - `World.Rooms.Scene.Storage` — revision packing, packed CAS SQL, overlay/entry helpers.
  - `World.Rooms.Scene.Save` — Save orchestration, Verifier ripple gate, canonical merge.
  - `World.Rooms.Scene.SavePatches` — pure normalization and application of Save patches.

  Callers should use the `World.Rooms` facade; this module is the stable Scene facade.
  """

  import World.Rooms.Internal,
    only: [
      fetch_room: 2,
      map_read_error: 2,
      validate_room_id: 1
    ]

  alias World.Rooms.Room
  alias World.Rooms.Scene.Save
  alias World.Rooms.Scene.Storage

  @type room_id :: String.t()
  @type storage_error :: :storage_error
  @type save_meta :: Save.save_meta()

  @doc """
  x009e / x0109: pack canonical + overlay revisions for host-facing scene JSON.

  Each component must be `< 1_000_000` (stride). Host-clear bump and canonical
  advance (overlay → 0) never decrease packed revision so client GenRev
  watermarks stay monotonic within a `host_generation`.
  """
  @spec pack_revision(non_neg_integer(), non_neg_integer()) ::
          {:ok, non_neg_integer()} | {:error, :invalid_revision}
  defdelegate pack_revision(canonical, overlay), to: Storage

  @doc "x009e: unpack host `expected_revision` into `{canonical, overlay}`."
  @spec unpack_revision(non_neg_integer()) ::
          {:ok, non_neg_integer(), non_neg_integer()} | {:error, :invalid_revision}
  defdelegate unpack_revision(packed), to: Storage

  @doc "Return the scene definition for an existing room (x0027)."
  @spec scene(room_id()) ::
          {:ok, map()} | {:error, :invalid_room_id | :not_found | storage_error()}
  def scene(room_id) when is_binary(room_id) do
    with :ok <- validate_room_id(room_id) do
      case Room.get_by_room_id(room_id) do
        {:ok, %Room{scene: scene}} when is_map(scene) -> {:ok, scene}
        {:ok, nil} -> {:error, :not_found}
        {:error, error} -> map_read_error(error, :scene)
      end
    end
  end

  def scene(_), do: {:error, :invalid_room_id}

  @doc """
  x009e: canonical scene ⊕ session_overlay for GET / ManifestSeal.

  Returns a DemoScene-shaped map with packed `revision` and merged `entries`.
  """
  @spec composed_scene(room_id()) ::
          {:ok, map()}
          | {:error, :invalid_room_id | :not_found | :invalid_revision | storage_error()}
  def composed_scene(room_id) when is_binary(room_id) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- fetch_room(room_id, :composed_scene) do
      Storage.compose_room_scene(room)
    end
  end

  def composed_scene(_), do: {:error, :invalid_room_id}

  @doc false
  @spec compose_room_scene(Room.t()) :: {:ok, map()} | {:error, :invalid_revision}
  defdelegate compose_room_scene(room), to: Storage

  @doc """
  x009e: append one mesh entry to `session_overlay` (active host temporary).

  Allocates `entity_id` against composed entries (no collision with canonical).
  Atomic packed CAS: SQL requires both canonical and overlay revisions.
  """
  @spec append_overlay_entry(room_id(), map(), non_neg_integer(), non_neg_integer()) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_entry
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | :scene_entries_exceeded
             | :scene_bytes_exceeded
             | storage_error()}
  def append_overlay_entry(room_id, entry, expected_canonical_revision, expected_overlay_revision)
      when is_binary(room_id) and is_map(entry) and is_integer(expected_canonical_revision) and
             expected_canonical_revision >= 0 and is_integer(expected_overlay_revision) and
             expected_overlay_revision >= 0 do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- fetch_room(room_id, :append_overlay_entry),
         {:ok, overlay} <- Storage.require_overlay(room.session_overlay) do
      composed_entries = Storage.scene_entries(room.scene) ++ Storage.scene_entries(overlay)

      with {:ok, current_overlay} <- Storage.scene_revision(overlay),
           {:ok, current_canon} <- Storage.scene_revision(room.scene),
           :ok <- Storage.match_expected_revision(current_overlay, expected_overlay_revision),
           :ok <- Storage.match_expected_revision(current_canon, expected_canonical_revision),
           :ok <- Storage.ensure_revision_headroom(expected_overlay_revision),
           {:ok, normalized} <- Storage.normalize_mesh_entry(entry),
           {:ok, next_overlay} <-
             put_overlay_entry(overlay, composed_entries, normalized, expected_overlay_revision),
           :ok <-
             Storage.cas_set_overlay(
               room_id,
               expected_canonical_revision,
               expected_overlay_revision,
               next_overlay
             ),
           {:ok, fresh} <- fetch_room(room_id, :append_overlay_entry) do
        Storage.compose_room_scene(fresh)
      end
    end
  end

  def append_overlay_entry(_, _, _, _), do: {:error, :invalid_room_id}

  @doc """
  x009e: delete one mesh entry from `session_overlay` by entity_id.
  """
  @spec delete_overlay_entry(room_id(), non_neg_integer(), non_neg_integer(), non_neg_integer()) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :entry_not_found
             | :not_mesh_entry
             | :ambiguous_entity_id
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | storage_error()}
  def delete_overlay_entry(
        room_id,
        entity_id,
        expected_canonical_revision,
        expected_overlay_revision
      )
      when is_binary(room_id) and is_integer(entity_id) and entity_id >= 0 and
             is_integer(expected_canonical_revision) and expected_canonical_revision >= 0 and
             is_integer(expected_overlay_revision) and expected_overlay_revision >= 0 do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- fetch_room(room_id, :delete_overlay_entry),
         {:ok, overlay} <- Storage.require_overlay(room.session_overlay) do
      with {:ok, current_overlay} <- Storage.scene_revision(overlay),
           {:ok, current_canon} <- Storage.scene_revision(room.scene),
           :ok <- Storage.match_expected_revision(current_overlay, expected_overlay_revision),
           :ok <- Storage.match_expected_revision(current_canon, expected_canonical_revision),
           :ok <- Storage.ensure_revision_headroom(expected_overlay_revision),
           {:ok, next_overlay} <-
             build_deleted_scene(overlay, entity_id, expected_overlay_revision),
           :ok <-
             Storage.cas_set_overlay(
               room_id,
               expected_canonical_revision,
               expected_overlay_revision,
               next_overlay
             ),
           {:ok, fresh} <- fetch_room(room_id, :delete_overlay_entry) do
        Storage.compose_room_scene(fresh)
      end
    end
  end

  def delete_overlay_entry(_, _, _, _), do: {:error, :invalid_room_id}

  @doc """
  x00b7 / x0109: merge `session_overlay` entries into canonical `scene` and clear
  overlay (`empty_overlay`: rev → **0**, entries `[]`).

  **Auth:** not checked here. Callers must authorize active_host + scene writer
  (HTTP: `ensure_active_host` + `ensure_scene_writer`).

  Keeps overlay `entity_id`s on merge. Empty overlay **and** empty patches is
  idempotent (returns composed, no CAS / no rev change — x00b7). Non-empty
  `parents` / `fields` always CAS-write (x00b8). Successful CAS advances
  canonical and resets overlay revision to 0 (not bump). Returns **composed**
  scene.
  """
  @spec save_overlay_to_canonical(room_id(), non_neg_integer(), non_neg_integer()) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_entry
             | :parent_cycle
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | :scene_entries_exceeded
             | :scene_bytes_exceeded
             | :destructive_save_rejected
             | :ripple_verification_failed
             | :spawn_ticket_required
             | :spawn_ticket_invalid
             | storage_error()}
  defdelegate save_overlay_to_canonical(
                room_id,
                expected_canonical_revision,
                expected_overlay_revision
              ),
              to: Save

  @doc "Same as `save_overlay_to_canonical/3`, applying additional Save `patches` (`parents` / `fields` / `spawns` / `duplicates` / `despawns` / `components`)."
  @spec save_overlay_to_canonical(room_id(), non_neg_integer(), non_neg_integer(), map()) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_entry
             | :parent_cycle
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | :scene_entries_exceeded
             | :scene_bytes_exceeded
             | :destructive_save_rejected
             | :ripple_verification_failed
             | :spawn_ticket_required
             | :spawn_ticket_invalid
             | storage_error()}
  defdelegate save_overlay_to_canonical(
                room_id,
                expected_canonical_revision,
                expected_overlay_revision,
                patches
              ),
              to: Save

  @doc "Same as `save_overlay_to_canonical/4`, forwarding `meta` (such as `:actor_sub` and `:op_chain_hash`) to `World.Verifier.verify_ripple/3`."
  @spec save_overlay_to_canonical(
          room_id(),
          non_neg_integer(),
          non_neg_integer(),
          map(),
          save_meta()
        ) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_entry
             | :parent_cycle
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | :scene_entries_exceeded
             | :scene_bytes_exceeded
             | :destructive_save_rejected
             | :ripple_verification_failed
             | :spawn_ticket_required
             | :spawn_ticket_invalid
             | storage_error()}
  defdelegate save_overlay_to_canonical(
                room_id,
                expected_canonical_revision,
                expected_overlay_revision,
                patches,
                meta
              ),
              to: Save

  @doc """
  Append one mesh SceneEntry (x006d / x0082 / x009e).

  **Auth:** not checked here (x009d). Callers must have already authorized a canonical
  scene writer (HTTP: `ensure_active_host` + `ensure_scene_writer`).

  Assigns the next free content `entity_id` (max non-user_root id + 1, floor 100;
  if the candidate lands in the Presence user_root band, jumps to
  `World.Protocol.user_root_entity_after_band/0` — x009b).
  Atomic packed CAS on canonical + overlay revisions. Returns the updated **canonical**
  scene map (HTTP composes separately).
  """
  @spec append_scene_entry(room_id(), map(), non_neg_integer(), non_neg_integer()) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_entry
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | :scene_entries_exceeded
             | :scene_bytes_exceeded
             | storage_error()}
  def append_scene_entry(room_id, entry, expected_canonical_revision, expected_overlay_revision)
      when is_binary(room_id) and is_map(entry) and is_integer(expected_canonical_revision) and
             expected_canonical_revision >= 0 and is_integer(expected_overlay_revision) and
             expected_overlay_revision >= 0 do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- fetch_room(room_id, :append_scene_entry),
         {:ok, overlay} <- Storage.require_overlay(room.session_overlay),
         {:ok, current_canon} <- Storage.scene_revision(room.scene),
         {:ok, current_overlay} <- Storage.scene_revision(overlay),
         :ok <- Storage.match_expected_revision(current_canon, expected_canonical_revision),
         :ok <- Storage.match_expected_revision(current_overlay, expected_overlay_revision),
         :ok <- Storage.ensure_revision_headroom(expected_canonical_revision),
         {:ok, normalized} <- Storage.normalize_mesh_entry(entry),
         {:ok, next_scene} <-
           build_appended_scene(room.scene, normalized, expected_canonical_revision),
         :ok <-
           Storage.cas_set_scene(
             room_id,
             expected_canonical_revision,
             expected_overlay_revision,
             next_scene
           ) do
      {:ok, next_scene}
    end
  end

  def append_scene_entry(_, _, _, _), do: {:error, :invalid_room_id}

  @doc """
  Remove one mesh SceneEntry by `entity_id` (x007b / x0082 / x009e).

  **Auth:** not checked here (x009d). Callers must have already authorized a canonical
  scene writer (HTTP: `ensure_active_host` + `ensure_scene_writer`).

  Requires the entry to carry a 64-hex `blake3` (same selection as put-back).
  Rejects missing entity, empty/invalid blake3, and non-list scenes.
  Atomic packed CAS on canonical + overlay revisions. Returns the updated **canonical**
  scene map.
  """
  @spec delete_scene_entry(room_id(), non_neg_integer(), non_neg_integer(), non_neg_integer()) ::
          {:ok, map()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :entry_not_found
             | :not_mesh_entry
             | :ambiguous_entity_id
             | :scene_revision_conflict
             | :invalid_scene_revision
             | :invalid_revision
             | storage_error()}
  def delete_scene_entry(
        room_id,
        entity_id,
        expected_canonical_revision,
        expected_overlay_revision
      )
      when is_binary(room_id) and is_integer(entity_id) and entity_id >= 0 and
             is_integer(expected_canonical_revision) and expected_canonical_revision >= 0 and
             is_integer(expected_overlay_revision) and expected_overlay_revision >= 0 do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- fetch_room(room_id, :delete_scene_entry),
         {:ok, overlay} <- Storage.require_overlay(room.session_overlay),
         {:ok, current_canon} <- Storage.scene_revision(room.scene),
         {:ok, current_overlay} <- Storage.scene_revision(overlay),
         :ok <- Storage.match_expected_revision(current_canon, expected_canonical_revision),
         :ok <- Storage.match_expected_revision(current_overlay, expected_overlay_revision),
         :ok <- Storage.ensure_revision_headroom(expected_canonical_revision),
         {:ok, next_scene} <-
           build_deleted_scene(room.scene, entity_id, expected_canonical_revision),
         :ok <-
           Storage.cas_set_scene(
             room_id,
             expected_canonical_revision,
             expected_overlay_revision,
             next_scene
           ) do
      {:ok, next_scene}
    end
  end

  def delete_scene_entry(_, _, _, _), do: {:error, :invalid_room_id}

  defp put_overlay_entry(overlay, composed_entries, normalized, expected_revision) do
    next_id = Storage.next_entity_id(composed_entries)
    entry = Map.put(normalized, "entity_id", next_id)
    overlay_entries = Storage.scene_entries(overlay)

    {:ok,
     %{
       "revision" => expected_revision + 1,
       "entries" => overlay_entries ++ [entry]
     }}
  end

  defp build_appended_scene(scene, normalized, expected_revision) when is_map(scene) do
    entries = Map.get(scene, "entries") || Map.get(scene, :entries) || []

    if is_list(entries) do
      put_appended_entry(scene, entries, normalized, expected_revision)
    else
      {:error, :invalid_entry}
    end
  end

  defp put_appended_entry(scene, entries, normalized, expected_revision) do
    next_id = Storage.next_entity_id(entries)
    entry = Map.put(normalized, "entity_id", next_id)

    base = %{
      "revision" => expected_revision + 1,
      "locomotion" => Map.get(scene, "locomotion") || Map.get(scene, :locomotion),
      "entries" => entries ++ [entry]
    }

    {:ok, Storage.preserve_existing_components(base, scene)}
  end

  defp build_deleted_scene(scene, entity_id, expected_revision) when is_map(scene) do
    entries = Map.get(scene, "entries") || Map.get(scene, :entries) || []
    delete_mesh_entry(scene, entries, entity_id, expected_revision)
  end

  defp delete_mesh_entry(_scene, entries, _entity_id, _expected_revision)
       when not is_list(entries) do
    {:error, :entry_not_found}
  end

  defp delete_mesh_entry(scene, entries, entity_id, expected_revision) do
    # Exactly one matching entity_id; corrupt duplicates fail closed (x007b review).
    case Enum.split_with(entries, fn e -> Storage.entry_entity_id(e) == entity_id end) do
      {[], _} ->
        {:error, :entry_not_found}

      {[target], rest} ->
        if Storage.mesh_blake3?(target) do
          base = %{
            "revision" => expected_revision + 1,
            "locomotion" => Map.get(scene, "locomotion") || Map.get(scene, :locomotion),
            "entries" => rest
          }

          {:ok, Storage.preserve_existing_components(base, scene)}
        else
          {:error, :not_mesh_entry}
        end

      {_dupes, _rest} ->
        {:error, :ambiguous_entity_id}
    end
  end
end
