defmodule World.Rooms do
  @moduledoc """
  Room ledger facade (x0028).

  **x00d6 / s-847 module split:** this module is the stable public facade (`defdelegate` to
  guarantee-scoped submodules). Implementation lives in:
  - internal storage-error / overlay-SQL / lease helpers (not public API),
  - `World.Rooms.Create` (Room creation + atomic `OwnerQuota` TX enforcement),
  - `World.Rooms.Access` (owner / editors / eligible hosts / visibility reads and updates),
  - `World.Rooms.RoomKey` (rotate / grace / due sweep / narrow-rotate CAS / deny-list),
  - `World.Rooms.Catalog` (`list_visible_summaries/3`),
  - `World.Rooms.Scene` (canonical + overlay packed CAS, Save, entry append/delete),
  - `World.Rooms.Lease` (host lease / handover / takeover / sweep / host_generation claim).

  Existing `World.Rooms.foo` callers are unchanged; behavior is a pure move.

  Guarantees:
  - create / owner / scene / visibility backed by Ash + SQLite (survives restart).
  - `append_scene_entry/4` / `delete_scene_entry/4` are atomic packed CAS; canonical writer
    authorization is the caller's responsibility (`ensure_active_host/2` and `ensure_scene_writer/2`).
  - `create/4` enforces `max_rooms_per_owner` in a single `:immediate` TX (`OwnerQuota`).
  - Visibility narrow, `rotate_room_key/2`, `kick_sub/3`, and `promote_content_rating/3` bump
    `room_key_epoch` via CAS and retain the previous key in `RoomKeyGrace`.
  - Host leases, handover nominations, takeovers, and overlay clears remain world-authoritative.

  Non-guarantees: full UGC editor; multi-node replication; entity_id remap on Save collision;
  live Reparent/SetField/Spawn CAS; signed HostDelegation JWT; already-issued Room Token JWT
  revocation; grace durability across world restart; Room physical DELETE (and quota decrement).
  """

  alias World.Rooms.Access
  alias World.Rooms.Catalog
  alias World.Rooms.Create
  alias World.Rooms.Lease
  alias World.Rooms.Room
  alias World.Rooms.RoomKey
  alias World.Rooms.Scene

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error
  @type catalog_summary :: Catalog.catalog_summary()

  # ── Creation & lookup ────────────────────────────────────────────────────────

  @doc "See `World.Rooms.Create.create/5`."
  @spec create(room_id() | nil, owner_sub(), String.t(), String.t(), keyword()) ::
          {:ok, room_id(), String.t(), String.t()}
          | {:error,
             :invalid_room_id
             | :already_exists
             | :missing_owner
             | :invalid_visibility
             | :invalid_content_rating
             | :invalid_display_name
             | :invalid_description
             | :invalid_thumbnail_uri
             | :owner_room_cap_exceeded
             | storage_error()}
  defdelegate create(
                room_id,
                owner_sub,
                visibility \\ "public",
                content_rating \\ "all_ages",
                opts \\ []
              ),
              to: Create

  @doc "Fetch room row once (owner + visibility + scene)."
  @spec get(room_id()) ::
          {:ok, Room.t()} | {:error, :invalid_room_id | :not_found | storage_error()}
  defdelegate get(room_id), to: World.Rooms.Internal, as: :get_room

  # ── Access, roles & visibility (`World.Rooms.Access`) ────────────────────────

  @doc "See `World.Rooms.Access.require_existing/1`."
  @spec require_existing(room_id()) ::
          :ok | {:error, :invalid_room_id | :not_found | storage_error()}
  defdelegate require_existing(room_id), to: Access

  @doc "See `World.Rooms.Access.owner/1`."
  @spec owner(room_id()) ::
          {:ok, owner_sub()} | {:error, :invalid_room_id | :not_found | storage_error()}
  defdelegate owner(room_id), to: Access

  @doc "See `World.Rooms.Access.ensure_owner/2`."
  @spec ensure_owner(room_id(), owner_sub()) ::
          :ok | {:error, :not_found | :forbidden_host | :invalid_room_id | storage_error()}
  defdelegate ensure_owner(room_id, sub), to: Access

  @doc "See `World.Rooms.Access.ensure_scene_writer/2`."
  @spec ensure_scene_writer(room_id(), owner_sub()) ::
          :ok
          | {:error, :not_found | :forbidden_scene_writer | :invalid_room_id | storage_error()}
  defdelegate ensure_scene_writer(room_id, sub), to: Access

  @doc "See `World.Rooms.Access.editor_subs/1`."
  @spec editor_subs(Room.t() | term()) :: [owner_sub()]
  defdelegate editor_subs(room), to: Access

  @doc "See `World.Rooms.Access.set_editor_subs/3`."
  @spec set_editor_subs(room_id(), owner_sub(), [owner_sub()]) ::
          :ok
          | {:error,
             :not_found
             | :forbidden_host
             | :invalid_room_id
             | :invalid_editors
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate set_editor_subs(room_id, owner_sub, editors), to: Access

  @doc "See `World.Rooms.Access.set_eligible_host_subs/3`."
  @spec set_eligible_host_subs(room_id(), owner_sub(), [owner_sub()]) ::
          {:ok, [owner_sub()]}
          | {:error,
             :not_found
             | :forbidden_host
             | :invalid_room_id
             | :invalid_eligible
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate set_eligible_host_subs(room_id, owner_sub, subs), to: Access

  @doc "See `World.Rooms.Access.set_allow_federated_exhibit/3`."
  @spec set_allow_federated_exhibit(room_id(), owner_sub(), boolean()) ::
          {:ok, boolean()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_federated_exhibit
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate set_allow_federated_exhibit(room_id, owner_sub, allow), to: Access

  @doc "See `World.Rooms.Access.denied_subs/1`."
  @spec denied_subs(Room.t() | term()) :: [owner_sub()]
  defdelegate denied_subs(room), to: Access

  @doc "See `World.Rooms.Access.visibility/1`."
  @spec visibility(room_id()) ::
          {:ok, String.t()} | {:error, :invalid_room_id | :not_found | storage_error()}
  defdelegate visibility(room_id), to: Access

  @doc "See `World.Rooms.Access.set_visibility/3`."
  @spec set_visibility(room_id(), owner_sub(), String.t()) ::
          {:ok, String.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_visibility
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate set_visibility(room_id, sub, visibility), to: Access

  # ── RoomKey & deny-list (`World.Rooms.RoomKey`) ──────────────────────────────

  @doc "x0105: whether `sub` is denied for this room (owner never denied)."
  @spec denied?(Room.t(), owner_sub()) :: boolean()
  defdelegate denied?(room, sub), to: RoomKey

  @doc """
  x0105: owner kick — deny target + rotate key in one CAS.
  Returns `{:ok, epoch, denied_subs}`. Already-denied is idempotent (no rotate).
  Clears `handover_candidate` when the DB candidate is the kick target (deny-list bind).
  """
  @spec kick_sub(room_id(), owner_sub(), owner_sub()) ::
          {:ok, non_neg_integer(), [owner_sub()]}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_target
             | :invalid_denied
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate kick_sub(room_id, owner_sub, target_sub), to: RoomKey

  @doc "x0105: owner replaces `denied_subs` (undeny / bulk). Adds rotate in same CAS."
  @spec set_denied_subs(room_id(), owner_sub(), [owner_sub()]) ::
          {:ok, [owner_sub()]}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_denied
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate set_denied_subs(room_id, owner_sub, subs), to: RoomKey

  @doc "See `World.Rooms.RoomKey.rotate_room_key/2`."
  defdelegate rotate_room_key(room_id, sub), to: RoomKey

  @doc "See `World.Rooms.RoomKey.promote_content_rating/3` (x0147; promote-only + key rotate)."
  defdelegate promote_content_rating(room_id, owner_sub, rating), to: RoomKey

  @doc "See `World.Rooms.RoomKey.rotate_for_relation_change/2` / `/3` (x00a0 / x00d7)."
  defdelegate rotate_for_relation_change(sub_a, sub_b), to: RoomKey

  @doc "See `World.Rooms.RoomKey.rotate_for_relation_change/3`."
  defdelegate rotate_for_relation_change(sub_a, sub_b, opts), to: RoomKey

  @doc "See `World.Rooms.RoomKey.rotate_due_room_keys/1`."
  defdelegate rotate_due_room_keys(hours), to: RoomKey

  @doc false
  defdelegate generate_room_key_hex(), to: RoomKey

  @doc "See `World.Rooms.RoomKey.room_key_for_token/1`."
  defdelegate room_key_for_token(hex), to: RoomKey

  # ── Scene (canonical + overlay CAS · `World.Rooms.Scene`) ────────────────────

  @doc "See `World.Rooms.Scene.pack_revision/2`."
  defdelegate pack_revision(canonical, overlay), to: Scene

  @doc "See `World.Rooms.Scene.unpack_revision/1`."
  defdelegate unpack_revision(packed), to: Scene

  @doc "See `World.Rooms.Scene.scene/1`."
  defdelegate scene(room_id), to: Scene

  @doc "See `World.Rooms.Scene.composed_scene/1`."
  defdelegate composed_scene(room_id), to: Scene

  @doc false
  defdelegate compose_room_scene(room), to: Scene

  @doc "See `World.Rooms.Scene.append_overlay_entry/4`."
  defdelegate append_overlay_entry(room_id, entry, expected_canonical, expected_overlay),
    to: Scene

  @doc "See `World.Rooms.Scene.delete_overlay_entry/4`."
  defdelegate delete_overlay_entry(room_id, entity_id, expected_canonical, expected_overlay),
    to: Scene

  @doc "See `World.Rooms.Scene.save_overlay_to_canonical/3`."
  defdelegate save_overlay_to_canonical(room_id, expected_canonical, expected_overlay),
    to: Scene

  @doc "See `World.Rooms.Scene.save_overlay_to_canonical/4`."
  defdelegate save_overlay_to_canonical(room_id, expected_canonical, expected_overlay, patches),
    to: Scene

  @doc "See `World.Rooms.Scene.save_overlay_to_canonical/5` (P1-2: `meta.actor_sub`)."
  defdelegate save_overlay_to_canonical(
                room_id,
                expected_canonical,
                expected_overlay,
                patches,
                meta
              ),
              to: Scene

  @doc "See `World.Rooms.Scene.append_scene_entry/4`."
  defdelegate append_scene_entry(room_id, entry, expected_canonical, expected_overlay),
    to: Scene

  @doc "See `World.Rooms.Scene.delete_scene_entry/4`."
  defdelegate delete_scene_entry(room_id, entity_id, expected_canonical, expected_overlay),
    to: Scene

  # ── Catalog (`World.Rooms.Catalog`) ──────────────────────────────────────────

  @doc "See `World.Rooms.Catalog.list_visible_summaries/3`."
  @spec list_visible_summaries(Plug.Conn.t(), owner_sub(), keyword()) ::
          {:ok, [catalog_summary()]} | {:error, storage_error()}
  def list_visible_summaries(conn, viewer_sub, opts \\ []),
    do: Catalog.list_visible_summaries(conn, viewer_sub, opts)

  # ── Lease (host lease / handover · `World.Rooms.Lease`) ──────────────────────

  @doc "See `World.Rooms.Lease.lease_view_public/1`."
  defdelegate lease_view_public(room), to: Lease

  @doc "See `World.Rooms.Lease.get_session/1`."
  defdelegate get_session(room_id), to: Lease

  @doc "See `World.Rooms.Lease.authorize_host_role/2`."
  defdelegate authorize_host_role(room, sub), to: Lease

  @doc "See `World.Rooms.Lease.activate_as_host/2`."
  defdelegate activate_as_host(room_id, sub), to: Lease

  @doc false
  defdelegate activate_as_host_cas(room_id, sub), to: Lease

  @doc "See `World.Rooms.Lease.renew_host_lease/2`."
  defdelegate renew_host_lease(room_id, sub), to: Lease

  @doc "See `World.Rooms.Lease.ensure_active_host/2`."
  defdelegate ensure_active_host(room_id, sub), to: Lease

  @doc "See `World.Rooms.Lease.handover/3`."
  defdelegate handover(room_id, caller_sub, target_sub), to: Lease

  @doc "See `World.Rooms.Lease.accept_handover/2`."
  defdelegate accept_handover(room_id, caller_sub), to: Lease

  @doc "See `World.Rooms.Lease.takeover/2`."
  defdelegate takeover(room_id, caller_sub), to: Lease

  @doc "See `World.Rooms.Lease.expire_due_host_leases/0`."
  defdelegate expire_due_host_leases(), to: Lease

  @doc "See `World.Rooms.Lease.claim_host_generation/2`."
  defdelegate claim_host_generation(room_id, host_pub), to: Lease

  @doc "See `World.Rooms.Lease.match_claimed_host/3`."
  defdelegate match_claimed_host(room_id, host_pub, host_generation), to: Lease
end
