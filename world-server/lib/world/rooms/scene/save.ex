defmodule World.Rooms.Scene.Save do
  @moduledoc """
  Room scene Save orchestration: merge `session_overlay` and patches into canonical `scene`.

  Guarantees:
  - Empty overlay + empty patches stays idempotent (no CAS / no revision change — x00b7).
  - Non-empty saves execute in two explicit phases:
    1. **Prepare (pure, zero side effects)**: verify revisions, patches, `:save` ripple ACL
       (`World.Verifier.verify_ripple/3`), patch application, `World.SpawnTicket.authorize/3`
       for both HTTP `spawn_tickets` and `asset_tickets`, blake3 provenance, and
       `World.SceneBudget` encoding. Any failure here leaves both DB and SpawnTicket claims
       untouched.
    2. **Commit**: atomically claim all pre-verified SpawnTickets and apply canonical
       advance + overlay reset (`rev → 0`, entries `[]`) in one packed CAS. Claims are
       rolled back on intra-batch claim conflict or `:scene_revision_conflict`.

  Non-guarantees: HTTP writer authorization (`World.Rooms.ensure_active_host/2` and
  `World.Rooms.ensure_scene_writer/2`) and host lease renewal (`World.Rooms.renew_host_lease/2`,
  run best-effort by `WorldWeb.RoomSceneController` after Save commit).

  Internal implementation unit for `World.Rooms.Scene`; external callers should use
  `World.Rooms` or `World.Rooms.Scene`.
  """

  import World.Rooms.Internal,
    only: [
      fetch_room: 2,
      validate_room_id: 1
    ]

  alias World.Rooms.Room
  alias World.Rooms.Scene.SavePatches
  alias World.Rooms.Scene.SaveTickets
  alias World.Rooms.Scene.Storage
  alias World.Verifier

  @type room_id :: String.t()
  @type storage_error :: :storage_error
  @type ticket_entry :: %{blake3: String.t(), spawn_ticket: term()}
  @type save_meta :: %{
          optional(:actor_sub) => String.t() | nil,
          optional(:op_chain_hash) => String.t() | nil,
          optional(:spawn_tickets) => [ticket_entry()] | nil,
          optional(String.t()) => term()
        }

  @doc """
  x00b7 / x0109: merge `session_overlay` entries into canonical `scene` and clear
  overlay (`empty_overlay`: rev → **0**, entries `[]`).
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
  def save_overlay_to_canonical(room_id, expected_canonical_revision, expected_overlay_revision)
      when is_binary(room_id) and is_integer(expected_canonical_revision) and
             expected_canonical_revision >= 0 and is_integer(expected_overlay_revision) and
             expected_overlay_revision >= 0 do
    save_overlay_to_canonical(
      room_id,
      expected_canonical_revision,
      expected_overlay_revision,
      %{}
    )
  end

  def save_overlay_to_canonical(_, _, _), do: {:error, :invalid_room_id}

  @doc "Same as `save_overlay_to_canonical/3`, applying additional Save `patches`."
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
  def save_overlay_to_canonical(
        room_id,
        expected_canonical_revision,
        expected_overlay_revision,
        patches
      )
      when is_binary(room_id) and is_integer(expected_canonical_revision) and
             expected_canonical_revision >= 0 and is_integer(expected_overlay_revision) and
             expected_overlay_revision >= 0 and is_map(patches) do
    save_overlay_to_canonical(
      room_id,
      expected_canonical_revision,
      expected_overlay_revision,
      patches,
      %{}
    )
  end

  def save_overlay_to_canonical(_, _, _, _), do: {:error, :invalid_room_id}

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
  def save_overlay_to_canonical(
        room_id,
        expected_canonical_revision,
        expected_overlay_revision,
        patches,
        meta
      )
      when is_binary(room_id) and is_integer(expected_canonical_revision) and
             expected_canonical_revision >= 0 and is_integer(expected_overlay_revision) and
             expected_overlay_revision >= 0 and is_map(patches) and is_map(meta) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- fetch_room(room_id, :save_overlay_to_canonical),
         {:ok, overlay} <- Storage.require_overlay(room.session_overlay),
         {:ok, current_canon} <- Storage.scene_revision(room.scene),
         {:ok, current_overlay} <- Storage.scene_revision(overlay),
         :ok <- Storage.match_expected_revision(current_canon, expected_canonical_revision),
         :ok <- Storage.match_expected_revision(current_overlay, expected_overlay_revision),
         {:ok, normalized} <- SavePatches.normalize_save_patches(patches) do
      maybe_commit_save_canonical(
        room_id,
        room,
        overlay,
        normalized,
        %{
          canon: expected_canonical_revision,
          overlay: expected_overlay_revision,
          actor_sub: meta_actor_sub(meta),
          op_chain_hash: meta_op_chain_hash(meta),
          spawn_tickets: meta_spawn_tickets(meta)
        }
      )
    end
  end

  def save_overlay_to_canonical(_, _, _, _, _), do: {:error, :invalid_room_id}

  # x00b7: empty overlay + empty patches → no CAS (rev 不変). x0109: that short-circuit
  # also skips overlay rev→0, so stride-ceiling recovery with empty overlay needs scene
  # CAS or a non-empty Save — not this path.
  defp maybe_commit_save_canonical(room_id, room, overlay, normalized, expected) do
    overlay_entries = Storage.scene_entries(overlay)

    if empty_save_fold?(overlay_entries, normalized) do
      Storage.compose_room_scene(room)
    else
      with {:ok, prepared} <-
             prepare_save_canonical(room_id, room, overlay_entries, normalized, expected) do
        commit_prepared_save(room_id, prepared, expected)
      end
    end
  end

  defp empty_save_fold?(overlay_entries, %{
         parents: parents,
         fields: fields,
         spawns: spawns,
         created_nodes: created_nodes,
         duplicates: duplicates,
         despawns: despawns,
         components: components
       }) do
    overlay_entries == [] and parents == [] and fields == [] and spawns == [] and
      created_nodes == [] and duplicates == [] and despawns == [] and is_nil(components)
  end

  defp meta_actor_sub(meta) when is_map(meta) do
    case Map.get(meta, :actor_sub) || Map.get(meta, "actor_sub") do
      sub when is_binary(sub) and sub != "" -> sub
      _ -> nil
    end
  end

  defp meta_op_chain_hash(meta) when is_map(meta) do
    case Map.get(meta, :op_chain_hash) || Map.get(meta, "op_chain_hash") do
      hash when is_binary(hash) and hash != "" -> hash
      _ -> nil
    end
  end

  defp meta_spawn_tickets(meta) when is_map(meta) do
    case Map.get(meta, :spawn_tickets) || Map.get(meta, "spawn_tickets") do
      list when is_list(list) -> list
      _ -> []
    end
  end

  # P1-2 / S25: durable Save ACL via Verifier.verify_ripple(:save). Count thresholds
  # are not used — owner may wipe; non-owner cannot despawn canonical scene objects.
  defp ensure_save_ripple(room_id, room, actor_sub, despawns, op_chain_hash) do
    ctx =
      %{
        actor_sub: actor_sub,
        owner_sub: room.owner_sub,
        canonical_despawns: canonical_despawn_ids(room.scene, despawns)
      }
      |> maybe_put_op_chain_hash(op_chain_hash)

    # Engine/infrastructure failure ≠ ACL reject (422 for reject, 500 for engine error).
    Verifier.check_ripple(room_id, :save, ctx, :destructive_save_rejected)
  end

  defp maybe_put_op_chain_hash(ctx, hash) when is_binary(hash) and hash != "",
    do: Map.put(ctx, :op_chain_hash, hash)

  defp maybe_put_op_chain_hash(ctx, _), do: ctx

  defp canonical_despawn_ids(scene, despawns) when is_list(despawns) do
    canonical_ids =
      scene
      |> Storage.scene_entries()
      |> Enum.filter(&non_user_root_entry?/1)
      |> Enum.map(&Storage.entry_entity_id/1)
      |> MapSet.new()

    Enum.filter(despawns, &MapSet.member?(canonical_ids, &1))
  end

  defp non_user_root_entry?(entry) do
    match?(:ok, SavePatches.reject_user_root_spawn_id(Storage.entry_entity_id(entry)))
  end

  # Phase 1 (pure, zero side effects): validate ripple ACL, apply patches, authorize tickets
  # without claiming, verify blake3 provenance, and check/encode SceneBudget.
  # patches + expected packed to keep arity ≤ 8 (Credo).
  defp prepare_save_canonical(room_id, room, overlay_entries, patches, expected) do
    %{
      parents: parents,
      fields: fields,
      spawns: spawns,
      created_nodes: created_nodes,
      duplicates: duplicates,
      despawns: despawns,
      components: components,
      asset_tickets: asset_tickets
    } = patches

    %{
      canon: canon_exp,
      actor_sub: actor_sub,
      op_chain_hash: op_chain_hash,
      spawn_tickets: spawn_tickets
    } = expected

    scene = room.scene

    # x0109: overlay resets to 0 on canonical advance — only canon needs headroom.
    with :ok <- Storage.ensure_revision_headroom(canon_exp),
         {:ok, merged} <- build_merged_canonical_scene(scene, overlay_entries, canon_exp),
         merged_entries = Storage.scene_entries(merged),
         # P1-2: permission gate before mutating entries (owner-only canonical despawn).
         :ok <- ensure_save_ripple(room_id, room, actor_sub, despawns, op_chain_hash),
         # x00b9 / s-1104: despawn -> spawn -> created_nodes -> duplicates -> parents -> fields.
         {:ok, after_despawns} <- SavePatches.apply_save_despawns(merged_entries, despawns),
         {:ok, after_spawns} <- SavePatches.apply_save_spawns(after_despawns, spawns),
         {:ok, after_created} <-
           SavePatches.apply_save_created_nodes(after_spawns, created_nodes),
         # S12 / s-1104: verify duplicate provenance against pre-despawn room entries +
         # authorized spawns + non-CAS created_nodes so arbitrary blake3 injection is impossible.
         {:ok, after_duplicates} <-
           SavePatches.apply_save_duplicates(
             after_created,
             duplicates,
             merged_entries ++ spawns ++ created_nodes
           ),
         {:ok, patched_entries} <-
           SavePatches.apply_save_patches(after_duplicates, parents, fields),
         # s-1104: when `components` is explicitly supplied, fail-closed on any orphan
         # owner_entity_id. When omitted alongside `despawns`, prune components whose owner
         # was removed so canonical never retains orphan components.
         {:ok, next_components} <-
           resolve_next_components(components, merged, patched_entries),
         # s-1102 / s-1117: pre-verify both HTTP spawn_tickets and standalone asset_tickets
         # without mutating the consume store; claims happen only in Phase 2 (commit).
         {:ok, verified_tickets} <-
           SaveTickets.verify_all(spawn_tickets ++ asset_tickets, room_id),
         # s-814 / s-1102: prevent ownership laundering via arbitrary blake3s in Save `fields`
         # patches or `StaticMesh` / `Texture2D` components (must exist in pre-save room,
         # this Save's ticketed `spawns`, or verified `asset_tickets`).
         allowed_blake3s =
           allowed_room_blake3s(merged, spawns, SaveTickets.entry_blake3s(asset_tickets)),
         :ok <- verify_fields_blake3_provenance(fields, allowed_blake3s),
         :ok <- verify_asset_uri_provenance(components, allowed_blake3s),
         next_scene =
           merged
           |> Map.put("entries", patched_entries)
           |> maybe_put_components(next_components),
         {:ok, encoded_scene, encoded_overlay} <-
           Storage.encode_scene_and_cleared_overlay(next_scene) do
      {:ok,
       %{
         encoded_scene: encoded_scene,
         encoded_overlay: encoded_overlay,
         verified_tickets: verified_tickets
       }}
    end
  end

  # Phase 2 (side effects only after Phase 1 succeeds): claim all verified tickets, commit
  # packed CAS, and release claims only on CAS revision conflict (or intra-batch claim race).
  defp commit_prepared_save(room_id, prepared, %{canon: canon_exp, overlay: overlay_exp}) do
    %{
      encoded_scene: encoded_scene,
      encoded_overlay: encoded_overlay,
      verified_tickets: verified_tickets
    } = prepared

    with {:ok, claimed_tickets} <- SaveTickets.claim_all(verified_tickets),
         :ok <-
           room_id
           |> Storage.cas_set_scene_and_cleared_overlay_encoded(
             canon_exp,
             overlay_exp,
             encoded_scene,
             encoded_overlay
           )
           |> SaveTickets.release_on_cas_conflict(claimed_tickets),
         {:ok, fresh} <- fetch_room(room_id, :save_overlay_to_canonical) do
      Storage.compose_room_scene(fresh)
    end
  end

  defp resolve_next_components(nil, merged, entries) when is_list(entries) do
    live_ids = MapSet.new(entries, &Storage.entry_entity_id/1)
    existing = Storage.scene_components(merged)

    pruned =
      Enum.filter(existing, fn c ->
        owner = Map.get(c, "owner_entity_id") || Map.get(c, :owner_entity_id)
        MapSet.member?(live_ids, owner)
      end)

    if length(pruned) == length(existing), do: {:ok, nil}, else: {:ok, pruned}
  end

  defp resolve_next_components(components, _merged, entries)
       when is_list(components) and is_list(entries) do
    live_ids = MapSet.new(entries, &Storage.entry_entity_id/1)

    all_exist? =
      Enum.all?(components, fn c ->
        owner = Map.get(c, "owner_entity_id") || Map.get(c, :owner_entity_id)
        MapSet.member?(live_ids, owner)
      end)

    if all_exist?, do: {:ok, components}, else: {:error, :invalid_entry}
  end

  defp verify_fields_blake3_provenance(fields, allowed) when is_list(fields) do
    requested =
      Enum.flat_map(fields, fn
        %{blake3: b} when is_binary(b) and b != "" -> [String.downcase(b)]
        %{"blake3" => b} when is_binary(b) and b != "" -> [String.downcase(b)]
        _ -> []
      end)

    if Enum.all?(requested, &MapSet.member?(allowed, &1)), do: :ok, else: {:error, :invalid_entry}
  end

  defp verify_fields_blake3_provenance(_, _allowed), do: :ok

  defp verify_asset_uri_provenance(nil, _allowed), do: :ok

  defp verify_asset_uri_provenance(components, allowed) when is_list(components) do
    requested = World.AssetUri.asset_uri_blake3s_from_components(components)

    if requested == [] do
      :ok
    else
      if Enum.all?(requested, &MapSet.member?(allowed, &1)) do
        :ok
      else
        {:error, :invalid_entry}
      end
    end
  end

  defp allowed_room_blake3s(merged, spawns, authorized_asset_blake3s) do
    existing = World.PlaceHashes.from_scene(merged)

    spawn_hashes =
      Enum.flat_map(spawns, fn
        %{"blake3" => b} when is_binary(b) -> [String.downcase(b)]
        %{blake3: b} when is_binary(b) -> [String.downcase(b)]
        _ -> []
      end)

    MapSet.new(existing ++ spawn_hashes ++ authorized_asset_blake3s)
  end

  defp maybe_put_components(scene, nil), do: scene
  defp maybe_put_components(scene, components), do: Map.put(scene, "components", components)

  defp build_merged_canonical_scene(scene, overlay_entries, expected_revision)
       when is_map(scene) and is_list(overlay_entries) do
    base = %{
      "revision" => expected_revision + 1,
      "locomotion" => Map.get(scene, "locomotion") || Map.get(scene, :locomotion),
      "entries" => Storage.scene_entries(scene) ++ overlay_entries
    }

    {:ok, Storage.preserve_existing_components(base, scene)}
  end

  defp build_merged_canonical_scene(_, _, _), do: {:error, :invalid_entry}
end
