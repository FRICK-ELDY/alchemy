defmodule WorldWeb.RoomSceneController do
  @moduledoc """
  Room scene, session overlay, Save, and ManifestSeal HTTP API.

  Guarantees:
  - All routes require a host-role Room Token + `cnf.spk` HTTP PoP and active-host check.
  - Scene/overlay writes enforce `World.SpawnTicket` consumption and release claimed
    tickets on CAS revision conflict before returning `{:error, :scene_revision_conflict}`.
  - `create_scene_save/2` delegates two-phase Save preparation (`:save` ripple verification,
    patch/provenance/ticket pre-validation, budget encoding) and commit (ticket claim + packed
    CAS) to `World.Rooms.save_overlay_to_canonical/5`, so rejected or failing saves perform
    zero DB writes, zero ticket claims, and zero lease mutations.
  - `create_manifest_seal/2` validates `World.HostAttestation`, revision, and canonical
    manifest blake3 before signing `World.ManifestSeal`.

  Non-guarantees: room CRUD, host handover, PlaceRead issuance, or atomic coupling between
  `create_scene_save/2` canonical CAS commit and post-commit `renew_host_lease/2` (lease
  renewal after a committed Save is best-effort and logged on failure; steady-state lease
  extension is owned by host heartbeat).
  """

  use WorldWeb, :controller

  require Logger

  import WorldWeb.RoomAuthHelpers,
    only: [
      fetch_bearer: 1,
      normalize_room_token_error: 2,
      normalize_room_token_error: 3,
      require_host_token: 2,
      require_http_pop: 2,
      verify_room_snapshot_ripple: 5
    ]

  alias World.CanonicalManifest
  alias World.ManifestSeal
  alias World.PlaceHashes
  alias World.Rooms
  alias World.Token

  # Extra atoms for scene / overlay write + delete paths.
  @scene_write_passthrough [
    :spawn_ticket_required,
    :spawn_ticket_invalid,
    :forbidden_scene_writer,
    :invalid_revision,
    :scene_revision_conflict,
    :scene_entries_exceeded,
    :destructive_save_rejected,
    :scene_bytes_exceeded,
    :invalid_scene_revision,
    :invalid_entry,
    :parent_cycle
  ]

  @scene_delete_passthrough [
    :invalid_entity_id,
    :entry_not_found,
    :not_mesh_entry,
    :ambiguous_entity_id
  ]

  @manifest_seal_passthrough [
    :invalid_revision,
    :revision_mismatch,
    :invalid_manifest_blake3,
    :manifest_blake3_mismatch,
    :missing_host_attestation,
    :invalid_host_attestation,
    :attestation_room_mismatch,
    :stale_host_attestation,
    :invalid_scene_revision
  ]

  @doc """
  x0027: return world-authored scene definition. Authorization must be a **host** Room Token
  whose `sub` is the current ledger `active_host_sub` (x0080).

  x0098: response includes `owner_sub` (Room row) so the compute host can authorize
  inventory control from a guest+session whose `sub` matches the owner.

  Read path checks host credential only — it does **not** call `renew_host_lease/2`
  (unlike scene write / host_keys / manifest_seal). #308: Token issue also does not
  activate; heartbeat / Public live remain mutating paths, so GET-only hosts can
  still miss lease / never appear in Public.
  """
  def show_scene(conn, %{"room_id" => room_id}) do
    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         # Ledger gate only; intentionally no renew_host_lease on read.
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         {:ok, room} <- Rooms.get(room_id),
         {:ok, scene} <- Rooms.compose_room_scene(room) do
      # x0098 / x009e: composed scene (canonical ⊕ overlay) + owner_sub for Dual auth.
      json(
        conn,
        scene
        |> Map.put("room_id", room_id)
        |> Map.put("owner_sub", room.owner_sub)
      )
    else
      # Stored scene revision unusable server-side → 500 (not the 422 client-input atom).
      {:error, :invalid_revision} -> {:error, :invalid_revision_server}
      {:error, reason} -> normalize_room_token_error(reason, "scene")
    end
  end

  @doc """
  x006d / x0082 / x009d / x009e / x00b5: append one mesh SceneEntry (host Room Token + active
  ledger host + owner/editor scene writer + assets SpawnTicket).

  Body: `%{"blake3" => 64-hex, "expected_revision" => packed int, "spawn_ticket" => jwt,
  optional pose/color}`. Assigns `entity_id`, atomic packed CAS. Returned scene is
  **composed** (seal input).
  """
  def create_scene_entry(conn, %{"room_id" => room_id} = params) do
    {entry, spawn_ticket} = split_spawn_ticket_entry(params)

    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         :ok <- Rooms.ensure_scene_writer(room_id, claims["sub"]),
         {:ok, packed} <- ManifestSeal.parse_revision(Map.get(params, "expected_revision")),
         {:ok, canon_exp, overlay_exp} <- Rooms.unpack_revision(packed),
         :ok <-
           verify_room_snapshot_ripple(
             room_id,
             claims["sub"],
             :append_scene_entry,
             %{
               expected_canonical_revision: canon_exp,
               expected_overlay_revision: overlay_exp,
               blake3: Map.get(entry, "blake3")
             },
             params
           ),
         :ok <- Rooms.renew_host_lease(room_id, claims["sub"]),
         {:ok, ticket_claims} <-
           authorize_spawn_ticket(spawn_ticket, room_id, Map.get(entry, "blake3")),
         {:ok, _raw} <-
           room_id
           |> Rooms.append_scene_entry(entry, canon_exp, overlay_exp)
           |> release_spawn_on_cas_conflict(ticket_claims, entry),
         {:ok, scene} <- Rooms.composed_scene(room_id) do
      json(conn, Map.put(scene, "room_id", room_id))
    else
      {:error, reason} -> normalize_scene_error(reason, :scene_entry)
    end
  end

  @doc """
  x00b7 / x00b8 / x00b9 / s-1104 / s-1117: merge session_overlay into canonical, fold optional
  `spawns` / `created_nodes` / `duplicates` / `despawns` / `parents` / `fields` /
  `components` / `asset_tickets`, clear overlay (host Room Token + active host +
  owner/editor scene writer).

  All verification (`:save` ripple ACL, patch application, SpawnTicket authorization, blake3
  provenance, SceneBudget encoding) runs in `World.Rooms.save_overlay_to_canonical/5` before
  any SpawnTicket claim or DB write. Post-commit `renew_host_lease/2` is best-effort so a
  transient lease-renewal error never diverges HTTP status from an already-committed Save.

  Body: `%{"expected_revision" => packed int, "spawns"?, "created_nodes"?, "duplicates"?, "despawns"?, "parents"?, "fields"?, "components"?, "asset_tickets"?}`.
  Empty overlay + empty patches is idempotent. Returned scene is **composed**.
  """
  def create_scene_save(conn, %{"room_id" => room_id} = params) do
    spawns_raw = Map.get(params, "spawns") || []

    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         :ok <- Rooms.ensure_scene_writer(room_id, claims["sub"]),
         {:ok, packed} <- ManifestSeal.parse_revision(Map.get(params, "expected_revision")),
         {:ok, canon_exp, overlay_exp} <- Rooms.unpack_revision(packed),
         {:ok, stripped_spawns, spawn_tickets} <- extract_save_spawns(spawns_raw),
         patches = %{
           "parents" => Map.get(params, "parents") || [],
           "fields" => Map.get(params, "fields") || [],
           "spawns" => stripped_spawns,
           "created_nodes" => Map.get(params, "created_nodes") || [],
           "duplicates" => Map.get(params, "duplicates") || [],
           "despawns" => Map.get(params, "despawns") || [],
           "components" => Map.get(params, "components"),
           "asset_tickets" => Map.get(params, "asset_tickets") || []
         },
         {:ok, scene} <-
           Rooms.save_overlay_to_canonical(room_id, canon_exp, overlay_exp, patches, %{
             actor_sub: claims["sub"],
             op_chain_hash: Map.get(params, "op_chain_hash"),
             spawn_tickets: spawn_tickets
           }) do
      best_effort_renew_host_lease(room_id, claims["sub"], :scene_save)
      json(conn, Map.put(scene, "room_id", room_id))
    else
      {:error, reason} -> normalize_scene_error(reason, :scene_save)
    end
  end

  @doc """
  x007b / x0082 / x009d: remove one mesh SceneEntry by entity_id (host Room Token + active
  ledger host + owner/editor scene writer).

  Body: `%{"expected_revision" => int}`. Requires the entry to carry a 64-hex blake3.
  CAS-bumps revision. Returned scene is the new canonical seal input.
  """
  def delete_scene_entry(conn, %{"room_id" => room_id, "entity_id" => entity_id_param} = params) do
    with {:ok, entity_id} <- parse_entity_id(entity_id_param),
         {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         :ok <- Rooms.ensure_scene_writer(room_id, claims["sub"]),
         {:ok, packed} <- ManifestSeal.parse_revision(Map.get(params, "expected_revision")),
         {:ok, canon_exp, overlay_exp} <- Rooms.unpack_revision(packed),
         :ok <-
           verify_room_snapshot_ripple(
             room_id,
             claims["sub"],
             :delete_scene_entry,
             %{
               expected_canonical_revision: canon_exp,
               expected_overlay_revision: overlay_exp,
               entity_id: entity_id
             },
             params
           ),
         :ok <- Rooms.renew_host_lease(room_id, claims["sub"]),
         {:ok, _raw} <- Rooms.delete_scene_entry(room_id, entity_id, canon_exp, overlay_exp),
         {:ok, scene} <- Rooms.composed_scene(room_id) do
      json(conn, Map.put(scene, "room_id", room_id))
    else
      {:error, reason} -> normalize_scene_delete_error(reason, "scene delete")
    end
  end

  @doc """
  x009e / x00b5: append one mesh entry to session_overlay (active host + SpawnTicket;
  no scene writer required). Atomic packed CAS on canonical + overlay revisions.
  """
  def create_overlay_entry(conn, %{"room_id" => room_id} = params) do
    {entry, spawn_ticket} = split_spawn_ticket_entry(params)

    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         :ok <- Rooms.renew_host_lease(room_id, claims["sub"]),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         {:ok, packed} <- ManifestSeal.parse_revision(Map.get(params, "expected_revision")),
         {:ok, canon_exp, overlay_exp} <- Rooms.unpack_revision(packed),
         {:ok, ticket_claims} <-
           authorize_spawn_ticket(spawn_ticket, room_id, Map.get(entry, "blake3")),
         {:ok, scene} <-
           room_id
           |> Rooms.append_overlay_entry(entry, canon_exp, overlay_exp)
           |> release_spawn_on_cas_conflict(ticket_claims, entry) do
      json(conn, Map.put(scene, "room_id", room_id))
    else
      {:error, reason} -> normalize_scene_error(reason, :overlay_entry)
    end
  end

  @doc """
  x009e: delete one mesh entry from session_overlay by entity_id.
  """
  def delete_overlay_entry(conn, %{"room_id" => room_id, "entity_id" => entity_id_param} = params) do
    with {:ok, entity_id} <- parse_entity_id(entity_id_param),
         {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         :ok <- Rooms.renew_host_lease(room_id, claims["sub"]),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         {:ok, packed} <- ManifestSeal.parse_revision(Map.get(params, "expected_revision")),
         {:ok, canon_exp, overlay_exp} <- Rooms.unpack_revision(packed),
         {:ok, scene} <-
           Rooms.delete_overlay_entry(room_id, entity_id, canon_exp, overlay_exp) do
      json(conn, Map.put(scene, "room_id", room_id))
    else
      {:error, reason} -> normalize_scene_delete_error(reason, "overlay delete")
    end
  end

  defp parse_entity_id(id) when is_integer(id) and id >= 0, do: {:ok, id}

  defp parse_entity_id(id) when is_binary(id) do
    case Integer.parse(id) do
      {n, ""} when n >= 0 -> {:ok, n}
      _ -> {:error, :invalid_entity_id}
    end
  end

  defp parse_entity_id(_), do: {:error, :invalid_entity_id}

  @doc """
  x0026 / x0039: issue ManifestSeal JWT for **canonical** DB scene body.

  Authorization must be a **host** Room Token. Body requires `host_attestation`
  plus host-computed `revision` / `manifest_blake3` for mismatch rejection
  (oracle abolished — world recomputes hash from scene + attestation).
  """
  def create_manifest_seal(conn, %{"room_id" => room_id} = params) do
    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         {:ok, host_attestation} <- require_host_attestation(params),
         {:ok, host_revision} <- ManifestSeal.parse_revision(Map.get(params, "revision")),
         {:ok, host_blake3} <- ManifestSeal.parse_blake3(Map.get(params, "manifest_blake3")),
         {:ok, revision, host_generation, blake3} <-
           CanonicalManifest.canonical_blake3(room_id, host_attestation),
         :ok <- match_revision(host_revision, revision),
         :ok <- match_blake3(host_blake3, blake3),
         :ok <-
           verify_room_snapshot_ripple(
             room_id,
             claims["sub"],
             :manifest_seal,
             %{revision: revision, host_generation: host_generation, manifest_blake3: blake3},
             params
           ),
         :ok <- Rooms.renew_host_lease(room_id, claims["sub"]),
         {:ok, _scene_blake3s} <- PlaceHashes.put_for_seal(room_id, revision, blake3) do
      case ManifestSeal.generate(room_id, revision, host_generation, blake3, claims["sub"]) do
        {:ok, seal, ttl} ->
          json(conn, %{
            seal: seal,
            expires_in: ttl,
            room_id: room_id,
            revision: revision,
            host_generation: host_generation,
            manifest_blake3: blake3,
            token_type: "Bearer"
          })

        {:error, reason} ->
          {:error, {:manifest_seal_issue_failed, reason}}
      end
    else
      {:error, reason} -> normalize_manifest_seal_error(reason)
    end
  end

  # CLI hash failures: log here, Fallback maps the tagged tuple to the client JSON.
  defp normalize_manifest_seal_error({:cli_missing, _} = reason) do
    Logger.error("manifest-seal-hash missing: #{inspect(reason)}")
    {:error, reason}
  end

  defp normalize_manifest_seal_error({:cli_failed, _, _} = reason) do
    Logger.error("manifest-seal-hash failed: #{inspect(reason)}")
    {:error, reason}
  end

  defp normalize_manifest_seal_error({:unexpected_hash_output, _} = reason) do
    Logger.error("manifest-seal-hash bad output: #{inspect(reason)}")
    {:error, reason}
  end

  # Token.verify / auth failures only — CanonicalManifest/CLI errors must not land here.
  defp normalize_manifest_seal_error(reason),
    do: normalize_room_token_error(reason, "manifest-seal", @manifest_seal_passthrough)

  defp normalize_scene_error(reason, log_ctx),
    do: normalize_room_token_error(reason, log_ctx, @scene_write_passthrough)

  defp normalize_scene_delete_error(reason, log_ctx),
    do:
      normalize_room_token_error(
        reason,
        log_ctx,
        @scene_write_passthrough ++ @scene_delete_passthrough
      )

  defp require_host_attestation(%{"host_attestation" => token})
       when is_binary(token) and byte_size(token) > 0,
       do: {:ok, token}

  defp require_host_attestation(_), do: {:error, :missing_host_attestation}

  defp match_revision(host, canon) when host == canon, do: :ok
  defp match_revision(_, _), do: {:error, :revision_mismatch}

  defp match_blake3(host, canon) when host == canon, do: :ok
  defp match_blake3(_, _), do: {:error, :manifest_blake3_mismatch}

  # x00b5: strip SpawnTicket from scene/overlay append body before Rooms normalize.
  defp split_spawn_ticket_entry(params) do
    raw = Map.get(params, "entry") || Map.drop(params, ["room_id"])

    ticket =
      Map.get(raw, "spawn_ticket") || Map.get(raw, :spawn_ticket) ||
        Map.get(params, "spawn_ticket") || Map.get(params, :spawn_ticket)

    entry =
      raw
      |> Map.drop([
        "expected_revision",
        :expected_revision,
        "spawn_ticket",
        :spawn_ticket
      ])

    {entry, ticket}
  end

  defp authorize_spawn_ticket(ticket, room_id, blake3) do
    World.SpawnTicket.authorize_and_claim(ticket, room_id, blake3 || "")
  end

  # s-1117: Save is already committed in DB; lease renewal is best-effort so a concurrent
  # lease conflict or transient storage hiccup never diverges HTTP response from DB state.
  defp best_effort_renew_host_lease(room_id, sub, action) do
    case Rooms.renew_host_lease(room_id, sub) do
      :ok ->
        :ok

      {:error, reason} ->
        Logger.warning(
          "best-effort renew_host_lease failed after #{action} commit: room_id=#{room_id} reason=#{inspect(reason)}"
        )

        :ok
    end
  end

  # x00b9 / s-1117: purely split Save `spawns` into stripped entries and ticket descriptors;
  # verification and claiming stay inside `World.Rooms.Scene.Save`'s two-phase pipeline.
  defp extract_save_spawns(spawns) when is_list(spawns) do
    spawns
    |> Enum.reduce_while({:ok, [], []}, &extract_one_save_spawn/2)
    |> finalize_extracted_save_spawns()
  end

  defp extract_save_spawns(_), do: {:error, :invalid_entry}

  defp extract_one_save_spawn(spawn, {:ok, entries, tickets}) when is_map(spawn) do
    {entry, ticket} = split_spawn_ticket_entry(spawn)
    blake3 = Map.get(entry, "blake3") || Map.get(entry, :blake3) || ""
    ticket_entry = %{blake3: blake3, spawn_ticket: ticket}
    {:cont, {:ok, [entry | entries], [ticket_entry | tickets]}}
  end

  defp extract_one_save_spawn(_, _acc), do: {:halt, {:error, :invalid_entry}}

  defp finalize_extracted_save_spawns({:ok, entries, tickets}),
    do: {:ok, Enum.reverse(entries), Enum.reverse(tickets)}

  defp finalize_extracted_save_spawns({:error, _} = err), do: err

  defp release_spawn_claim(%{"jti" => jti}, blake3) when is_binary(jti) and is_binary(blake3) do
    World.SpawnTicket.release_claim(jti, blake3)
  end

  defp release_spawn_claim(_, _), do: :ok

  # x00b5: only CAS conflict releases claim (host retry). Other failures burn
  # `(jti,blake3)` — fail-closed; client must re-take_out / re-issue.
  defp release_spawn_on_cas_conflict(
         {:error, :scene_revision_conflict} = err,
         ticket_claims,
         entry
       ) do
    release_spawn_claim(ticket_claims, Map.get(entry, "blake3"))
    err
  end

  defp release_spawn_on_cas_conflict(result, _ticket_claims, _entry), do: result
end
