defmodule World.Rooms.Scene.Save do
  @moduledoc """
  Room scene Save orchestration: merge `session_overlay` and patches into canonical `scene`.

  Guarantees:
  - Empty overlay + empty patches stays idempotent (no CAS / no revision change — x00b7).
  - Non-empty saves verify canonical despawn ACL via `World.Verifier.verify_ripple/3` (`:save`)
    before mutating entries, apply patches in deterministic order (despawn → spawn →
    created_nodes → duplicate → parent/field), and commit canonical advance + overlay reset
    (`rev → 0`, entries `[]`) in one packed CAS.

  Non-guarantees: HTTP writer authorization (`World.Rooms.ensure_active_host/2` and
  `World.Rooms.ensure_scene_writer/2` remain the caller's responsibility).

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
  alias World.Rooms.Scene.Storage
  alias World.SpawnTicket
  alias World.Verifier

  @type room_id :: String.t()
  @type storage_error :: :storage_error
  @type save_meta :: %{optional(:actor_sub) => String.t(), optional(String.t()) => term()}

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

  @doc "Same as `save_overlay_to_canonical/4`, forwarding `meta` (such as `:actor_sub`) to `World.Verifier.verify_ripple/3`."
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
          actor_sub: meta_actor_sub(meta)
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
      commit_save_canonical(room_id, room, overlay_entries, normalized, expected)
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

  # P1-2 / S25: durable Save ACL via Verifier.verify_ripple(:save). Count thresholds
  # are not used — owner may wipe; non-owner cannot despawn canonical scene objects.
  defp ensure_save_ripple(room_id, room, actor_sub, despawns) do
    ctx = %{
      actor_sub: actor_sub,
      owner_sub: room.owner_sub,
      canonical_despawns: canonical_despawn_ids(room.scene, despawns)
    }

    case Verifier.verify_ripple(room_id, :save, ctx) do
      :ok -> :ok
      {:reject, _} -> {:error, :destructive_save_rejected}
      # Engine/infrastructure failure ≠ ACL reject (keep 422 for permission only).
      {:error, _} -> {:error, :storage_error}
    end
  end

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

  # patches + expected packed to keep arity ≤ 8 (Credo).
  defp commit_save_canonical(room_id, room, overlay_entries, patches, expected) do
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

    %{canon: canon_exp, overlay: overlay_exp, actor_sub: actor_sub} = expected
    scene = room.scene

    # x0109: overlay resets to 0 on canonical advance — only canon needs headroom.
    with :ok <- Storage.ensure_revision_headroom(canon_exp),
         {:ok, merged} <- build_merged_canonical_scene(scene, overlay_entries, canon_exp),
         merged_entries = Storage.scene_entries(merged),
         # P1-2: permission gate before mutating entries (owner-only canonical despawn).
         :ok <- ensure_save_ripple(room_id, room, actor_sub, despawns),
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
         # s-1102: verify standalone asset_tickets (e.g. independent Texture2D PNG blobs) via
         # World.SpawnTicket before merging their hashes into allowed_room_blake3s.
         {:ok, claimed_asset_tickets} <- authorize_save_asset_tickets(asset_tickets, room_id),
         # s-814 / s-1102: prevent ownership laundering via arbitrary blake3s in Save `fields`
         # patches or `StaticMesh` / `Texture2D` components (must exist in pre-save room,
         # this Save's ticketed `spawns`, or verified `asset_tickets`).
         allowed_blake3s =
           allowed_room_blake3s(merged, spawns, claimed_asset_blake3s(claimed_asset_tickets)),
         :ok <- verify_fields_blake3_provenance(fields, allowed_blake3s),
         :ok <- verify_asset_uri_provenance(components, allowed_blake3s),
         next_scene =
           merged
           |> Map.put("entries", patched_entries)
           |> maybe_put_components(next_components),
         :ok <-
           room_id
           |> Storage.cas_set_scene_and_cleared_overlay(canon_exp, overlay_exp, next_scene)
           |> release_asset_tickets_on_cas_conflict(claimed_asset_tickets),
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

  defp authorize_save_asset_tickets(asset_tickets, room_id) when is_list(asset_tickets) do
    asset_tickets
    |> Enum.reduce_while({:ok, []}, &authorize_one_asset_ticket(&1, &2, room_id))
    |> finalize_authorized_asset_tickets()
  end

  defp authorize_one_asset_ticket(%{blake3: blake3, spawn_ticket: ticket}, {:ok, acc}, room_id) do
    case SpawnTicket.authorize_and_claim(ticket, room_id, blake3) do
      {:ok, claims} ->
        {:cont, {:ok, [{claims, blake3} | acc]}}

      {:error, _} = err ->
        release_asset_ticket_claims(acc)
        {:halt, err}
    end
  end

  defp finalize_authorized_asset_tickets({:ok, acc}), do: {:ok, Enum.reverse(acc)}
  defp finalize_authorized_asset_tickets({:error, _} = err), do: err

  defp claimed_asset_blake3s(claimed) when is_list(claimed) do
    Enum.map(claimed, fn {_claims, blake3} -> blake3 end)
  end

  defp release_asset_ticket_claims(claimed) when is_list(claimed) do
    Enum.each(claimed, fn
      {%{"jti" => jti}, blake3} when is_binary(jti) and is_binary(blake3) ->
        SpawnTicket.release_claim(jti, blake3)

      _ ->
        :ok
    end)
  end

  defp release_asset_tickets_on_cas_conflict({:error, :scene_revision_conflict} = err, claimed) do
    release_asset_ticket_claims(claimed)
    err
  end

  defp release_asset_tickets_on_cas_conflict(result, _claimed), do: result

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
