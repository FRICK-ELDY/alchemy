defmodule World.Rooms.Lease do
  @moduledoc """
  Host lease, handover, takeover and `host_generation` claim (x0080 / x00a1 / x009e / **x010e**;
  x00d6 split from `World.Rooms`).

  Guarantees: lease transitions are SQL CAS on `rooms`; expired leases project as dormant on read
  (`lease_view_public/1`) and are durably cleared by `expire_due_host_leases/0`; overlay clear on
  host change fails closed at the revision stride.
  **x010e**: `renew_host_lease/2`, `ensure_active_host/2`, and `authorize_host_role/2` reject
  `denied_subs` (`:sub_denied`) so a kicked former host cannot keep heartbeat / host-token
  mutating paths alive after deny+rotate cleared the claim.

  Non-guarantees: scene mutation semantics, Room key rotation, catalog listing.

  Submodules:
  - `World.Rooms.Lease.Activation` — live lease activation, promotion, and renewal SQL CAS
  - `World.Rooms.Lease.Succession` — handover nomination/accept and manual takeover
  - `World.Rooms.Lease.Sweeper` — durable sweeper for expired leases, claims, and candidates
  - `World.Rooms.Lease.HostGeneration` — optimistic CAS `host_generation` / `attested_host_pub` claim and verification

  Callers should use the `World.Rooms` facade; this module coordinates live lease state and
  delegates activation SQL, succession, sweeping, and generation claims to its submodules.
  """

  import World.Rooms.Internal,
    only: [
      get_room: 1,
      lease_valid?: 1,
      validate_room_id: 1
    ]

  alias World.Rooms.Lease.Activation
  alias World.Rooms.Lease.HostGeneration
  alias World.Rooms.Lease.Succession
  alias World.Rooms.Lease.Sweeper
  alias World.Rooms.Room
  alias World.Rooms.RoomKey

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @host_lease_ttl_default_seconds 300
  @host_claim_ttl_default_seconds 900

  @doc "Public lease view for HTTP session summaries (expired → dormant projection)."
  @spec lease_view_public(Room.t()) :: Room.t()
  def lease_view_public(%Room{} = room), do: lease_view(room)

  @doc """
  x0080: re-read room with **read-only** lease view (expired active looks dormant).

  Does not write DB — durable expiry is `expire_due_host_leases/0` (sweeper).
  """
  @spec get_session(room_id()) ::
          {:ok, Room.t()} | {:error, :invalid_room_id | :not_found | storage_error()}
  def get_session(room_id) when is_binary(room_id) do
    with {:ok, %Room{} = room} <- get_room(room_id) do
      {:ok, lease_view(room)}
    end
  end

  def get_session(_), do: {:error, :invalid_room_id}

  @doc """
  x0080 / x00a1 / #308: whether `sub` may receive `role=host` Room Token.

  Allowed when:
  - live session (`state = active`, lease valid) and `sub == active_host_sub`, or
  - claimed-but-not-live (`state = dormant`, `active_host_sub == sub`) after
    takeover / accept, or
  - unclaimed dormant (or lease-expired projection), **no unexpired handover candidate**,
    `active_host_sub` empty, and `sub == owner_sub` (owner resume).
  Pending candidate blocks owner resume — owner cancels with `handover(nil)` first
  (explicit reclaim; never via renew/activate side effects).
  Token success does **not** make Public `active`; first host mutating API does.
  """
  @spec authorize_host_role(Room.t(), owner_sub()) ::
          :ok | {:error, :forbidden_host | :sub_denied}
  def authorize_host_role(%Room{} = room, sub) when is_binary(sub) and sub != "" do
    room = lease_view(room)

    cond do
      # x010e: deny-list before live/claimed/resume allow (owner never denied).
      RoomKey.denied?(room, sub) -> {:error, :sub_denied}
      host_role_allowed?(room, sub) -> :ok
      true -> {:error, :forbidden_host}
    end
  end

  def authorize_host_role(_, _), do: {:error, :forbidden_host}

  defp host_role_allowed?(%Room{} = room, sub) do
    live_host?(room, sub) or claimed_host?(room, sub) or owner_resume_unclaimed?(room, sub)
  end

  defp live_host?(%Room{} = room, sub),
    do: room.state == "active" and room.active_host_sub == sub

  defp claimed_host?(%Room{} = room, sub),
    do: room.state == "dormant" and room.active_host_sub == sub

  @doc """
  x0080 / x00a1 / #308: mark `sub` as live compute host and renew lease.

  Called from host **mutating** HTTP (host_keys / scene write / seal / overlay), not from
  Host Token issue. CAS: renew only if already live `active_host_sub`, or promote from
  dormant / lease-expired **without** an unexpired handover candidate.
  Candidate must `accept_handover/2` first; owner cancels with `handover(nil)` before resume.
  """
  @spec activate_as_host(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :sub_denied
             | :conflict
             | :invalid_revision
             | storage_error()}
  def activate_as_host(room_id, sub) when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         room = lease_view(room),
         :ok <- authorize_host_role(room, sub) do
      Activation.activate_host_token(room_id, sub)
    end
  end

  def activate_as_host(_, _), do: {:error, :invalid_room_id}

  @doc false
  def pending_handover_candidate?(%Room{} = room) do
    is_binary(room.handover_candidate_sub) and room.handover_candidate_sub != "" and
      match?(%DateTime{}, room.handover_candidate_expires_at) and
      DateTime.compare(room.handover_candidate_expires_at, DateTime.utc_now()) == :gt
  end

  @doc false
  @spec activate_as_host_cas(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id | :not_found | :conflict | :invalid_revision | storage_error()}
  def activate_as_host_cas(room_id, sub)
      when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id) do
      Activation.activate_host_token(room_id, sub)
    end
  end

  def activate_as_host_cas(_, _), do: {:error, :invalid_room_id}

  @doc """
  x0080 / #308: renew live lease, or promote authorized dormant/claimed host to live
  (heartbeat / seal / host_keys / scene write). Host Token issue does not call this.
  """
  @spec renew_host_lease(room_id(), owner_sub()) ::
          :ok
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :sub_denied
             | :conflict
             | :invalid_revision
             | storage_error()}
  def renew_host_lease(room_id, sub) when is_binary(room_id) and is_binary(sub) and sub != "" do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- reject_denied_host(room, sub) do
      case Activation.renew_active_host(room_id, sub) do
        {:ok, _} ->
          :ok

        {:error, :conflict} ->
          renew_or_promote_after_conflict(room_id, sub)

        other ->
          other
      end
    end
  end

  def renew_host_lease(_, _), do: {:error, :invalid_room_id}

  # x010e: kicked hosts must not renew/promote even if a stale claim row remains.
  defp reject_denied_host(%Room{} = room, sub) do
    if RoomKey.denied?(room, sub), do: {:error, :sub_denied}, else: :ok
  end

  # Live under another host → :conflict (TOCTOU). Otherwise promote dormant/claim.
  defp renew_or_promote_after_conflict(room_id, sub) do
    with {:ok, %Room{} = room} <- get_room(room_id),
         room = lease_view(room),
         :ok <- reject_live_other_host(room, sub) do
      activate_as_host_result(room_id, sub)
    end
  end

  defp reject_live_other_host(%Room{state: "active", active_host_sub: other}, sub)
       when is_binary(other) and other != sub,
       do: {:error, :conflict}

  defp reject_live_other_host(_, _), do: :ok

  defp activate_as_host_result(room_id, sub) do
    case activate_as_host(room_id, sub) do
      {:ok, _} -> :ok
      {:error, _} = err -> err
    end
  end

  @doc """
  x0080 / #308: host **credential** gate for host HTTP (name kept for callers).

  Passes when `sub` may act as compute host now:
  - live (`state=active` + valid lease + `active_host_sub`), or
  - claimed-not-live (dormant + unexpired claim deadline on `host_lease_expires_at`), or
  - unclaimed dormant owner resume (`owner_resume_unclaimed?/2`).

  Does **not** mint a Public live lease by itself — mutating paths call `renew_host_lease/2`.
  GET scene uses this gate without activating (Public stays empty until mutate).
  """
  @spec ensure_active_host(room_id(), owner_sub()) ::
          :ok
          | {:error,
             :not_found | :forbidden_host | :sub_denied | :invalid_room_id | storage_error()}
  def ensure_active_host(room_id, sub) when is_binary(room_id) and is_binary(sub) do
    with :ok <- validate_room_id(room_id),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- reject_denied_host(room, sub) do
      room = lease_view(room)

      cond do
        room.state == "active" and room.active_host_sub == sub ->
          :ok

        room.state == "dormant" and room.active_host_sub == sub ->
          :ok

        owner_resume_unclaimed?(room, sub) ->
          :ok

        true ->
          {:error, :forbidden_host}
      end
    end
  end

  def ensure_active_host(_, _), do: {:error, :invalid_room_id}

  defp owner_resume_unclaimed?(%Room{} = room, sub) do
    room.state == "dormant" and is_nil(room.active_host_sub) and room.owner_sub == sub and
      is_nil(room.handover_candidate_sub)
  end

  @doc """
  x0080 / x00a1 / #308 / **#445**: Graceful Handover stage A. See `World.Rooms.Lease.Succession.handover/3`.
  """
  @spec handover(room_id(), owner_sub(), owner_sub() | nil) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_target
             | :conflict
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate handover(room_id, caller_sub, target_sub), to: Succession

  @doc "x00a1 / #308: Handover stage B — candidate accepts nomination. See `World.Rooms.Lease.Succession.accept_handover/2`."
  @spec accept_handover(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :conflict
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate accept_handover(room_id, caller_sub), to: Succession

  @doc "x0080 / #308: Manual Takeover CAS while dormant / lease-expired. See `World.Rooms.Lease.Succession.takeover/2`."
  @spec takeover(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :conflict
             | :invalid_revision
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  defdelegate takeover(room_id, caller_sub), to: Succession

  @doc "Durable sweeper for expired host leases, claims, and handover candidates. See `World.Rooms.Lease.Sweeper.expire_due_host_leases/0`."
  @spec expire_due_host_leases() :: {non_neg_integer(), non_neg_integer()}
  defdelegate expire_due_host_leases(), to: Sweeper

  @doc "x003a: assign / reuse `host_generation` for an attested host_pub. See `World.Rooms.Lease.HostGeneration.claim_host_generation/2`."
  @spec claim_host_generation(room_id(), binary()) ::
          {:ok, pos_integer()}
          | {:error, :invalid_room_id | :not_found | :invalid_host_pub | storage_error()}
  defdelegate claim_host_generation(room_id, host_pub), to: HostGeneration

  @doc "x003a: verify `host_pub` + `host_generation` against room ledger. See `World.Rooms.Lease.HostGeneration.match_claimed_host/3`."
  @spec match_claimed_host(room_id(), binary(), pos_integer()) ::
          :ok
          | {:error,
             :invalid_room_id
             | :not_found
             | :invalid_host_pub
             | :stale_host_attestation
             | storage_error()}
  defdelegate match_claimed_host(room_id, host_pub, host_generation), to: HostGeneration

  # Read-only: expired live lease / claim TTL look unclaimed dormant; expired handover
  # candidate cleared without writing (GET / Waiting poll safe). Durable clear is sweeper.
  defp lease_view(%Room{} = room) do
    room =
      cond do
        room.state == "active" and not lease_valid?(room.host_lease_expires_at) ->
          %{room | state: "dormant", active_host_sub: nil, host_lease_expires_at: nil}

        # #308: claimed-dormant with past/missing claim TTL → unclaimed for authorize / CTA.
        room.state == "dormant" and is_binary(room.active_host_sub) and
            not lease_valid?(room.host_lease_expires_at) ->
          %{room | active_host_sub: nil, host_lease_expires_at: nil}

        true ->
          room
      end

    clear_expired_candidate_projection(room)
  end

  defp clear_expired_candidate_projection(%Room{} = room) do
    now = DateTime.utc_now()

    expired? =
      is_binary(room.handover_candidate_sub) and
        (not match?(%DateTime{}, room.handover_candidate_expires_at) or
           DateTime.compare(room.handover_candidate_expires_at, now) != :gt)

    if expired? do
      %{room | handover_candidate_sub: nil, handover_candidate_expires_at: nil}
    else
      room
    end
  end

  @doc false
  def host_lease_ttl_seconds do
    case Application.get_env(:world, :host_lease_ttl_seconds, @host_lease_ttl_default_seconds) do
      n when is_integer(n) and n > 0 -> n
      _ -> @host_lease_ttl_default_seconds
    end
  end

  # #308: longer than live lease by default — cold host spawn must finish before claim frees.
  @doc false
  def host_claim_ttl_seconds do
    case Application.get_env(:world, :host_claim_ttl_seconds, @host_claim_ttl_default_seconds) do
      n when is_integer(n) and n > 0 -> n
      _ -> @host_claim_ttl_default_seconds
    end
  end
end
