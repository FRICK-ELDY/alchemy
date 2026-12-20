defmodule World.Rooms.Lease.Activation do
  @moduledoc """
  SQL CAS transitions for activating, promoting, and renewing a live compute host lease.

  Guarantees:
  - Self/unclaimed promote from dormant preserves `session_overlay` (no revision bump).
  - Host change or lease-expired active reclaim clears `session_overlay` with stride headroom
    check (`overlay_clear_headroom_sql/0`).
  - Unexpired handover candidates and `denied_subs` callers are rejected at the SQL layer.

  Non-guarantees: read-only lease projection (`World.Rooms.Lease.lease_view_public/1`),
  handover/takeover succession (`World.Rooms.Lease.Succession`), or expiry sweeping.

  Internal implementation unit for `World.Rooms.Lease`; external callers should use
  `World.Rooms` or `World.Rooms.Lease`.
  """

  import World.Rooms.Internal,
    only: [
      cleared_overlay_sql: 0,
      get_room: 1,
      miss_after_overlay_clear: 1,
      overlay_clear_headroom_sql: 0,
      storage_error: 2
    ]

  alias World.Rooms.Lease
  alias World.Rooms.Room

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @doc """
  Activate or renew `sub` as live compute host via staged SQL CAS:
  1. renew while live lease is still valid,
  2. promote durable dormant unclaimed/self-claim keeping overlay,
  3. claim clearing overlay (for expired active lease).
  """
  @spec activate_host_token(room_id(), owner_sub()) ::
          {:ok, Room.t()}
          | {:error,
             :invalid_room_id | :not_found | :conflict | :invalid_revision | storage_error()}
  def activate_host_token(room_id, sub) do
    case cas_renew_active_host_while_lease_valid(room_id, sub) do
      {:ok, _} = ok ->
        ok

      {:error, :conflict} ->
        case cas_promote_self_or_unclaimed(room_id, sub) do
          {:ok, _} = ok -> ok
          {:error, :conflict} -> cas_claim_host_clearing_overlay(room_id, sub)
          {:error, _} = err -> err
        end

      {:error, _} = err ->
        err
    end
  end

  @doc """
  Heartbeat renewal SQL CAS for an already-active `active_host_sub`.
  """
  @spec renew_active_host(room_id(), owner_sub()) ::
          {:ok, Room.t()} | {:error, :invalid_room_id | :not_found | :conflict | storage_error()}
  def renew_active_host(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, Lease.host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET host_lease_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND state = 'active'
      AND active_host_sub = ?
    """

    case World.Repo.query(sql, [expires, room_id, sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :renew_host_lease)
    end
  end

  # #308: first live proof from durable dormant (unclaimed or unexpired self-claim) — keep overlay.
  # Lease-expired `state=active` rows still go through clear-overlay claim (x009e session end).
  # x010e: refuse denied callers at SQL (kick race after authorize_host_role).
  defp cas_promote_self_or_unclaimed(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, Lease.host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET active_host_sub = ?,
        state = 'active',
        host_lease_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND state = 'dormant'
      AND (
        active_host_sub IS NULL
        OR (
          active_host_sub = ?
          AND host_lease_expires_at IS NOT NULL
          AND host_lease_expires_at > ?
        )
      )
      AND (
        handover_candidate_sub IS NULL
        OR handover_candidate_expires_at IS NULL
        OR handover_candidate_expires_at <= ?
      )
      AND NOT EXISTS (
        SELECT 1 FROM json_each(COALESCE(denied_subs, '[]')) WHERE value = ?
      )
    """

    case World.Repo.query(sql, [sub, expires, room_id, sub, now, now, sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :activate_as_host)
    end
  end

  # Unlike heartbeat `renew_active_host/2`, refuse expired leases so activate
  # falls through to clear-overlay claim (session effectively ended).
  defp cas_renew_active_host_while_lease_valid(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, Lease.host_lease_ttl_seconds(), :second)

    sql = """
    UPDATE rooms
    SET host_lease_expires_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND state = 'active'
      AND active_host_sub = ?
      AND host_lease_expires_at IS NOT NULL
      AND host_lease_expires_at > ?
    """

    case World.Repo.query(sql, [expires, room_id, sub, now]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> {:error, :conflict}
      {:error, error} -> storage_error(error, :activate_as_host)
    end
  end

  defp cas_claim_host_clearing_overlay(room_id, sub) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    expires = DateTime.add(now, Lease.host_lease_ttl_seconds(), :second)

    # #308: promote unclaimed / self-claim / lease-expired only — never steal a live claim.
    # x010e: refuse denied callers at SQL.
    sql = """
    UPDATE rooms
    SET active_host_sub = ?,
        state = 'active',
        host_lease_expires_at = ?,
        handover_candidate_sub = NULL,
        handover_candidate_expires_at = NULL,
        session_overlay = #{cleared_overlay_sql()},
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND (
        active_host_sub IS NULL
        OR active_host_sub = ?
        OR (host_lease_expires_at IS NOT NULL AND host_lease_expires_at <= ?)
      )
      AND (
        state = 'dormant'
        OR host_lease_expires_at IS NULL
        OR host_lease_expires_at <= ?
      )
      AND (
        handover_candidate_sub IS NULL
        OR handover_candidate_expires_at IS NULL
        OR handover_candidate_expires_at <= ?
      )
      AND NOT EXISTS (
        SELECT 1 FROM json_each(COALESCE(denied_subs, '[]')) WHERE value = ?
      )
      AND #{overlay_clear_headroom_sql()}
    """

    case World.Repo.query(sql, [sub, expires, room_id, sub, now, now, now, sub]) do
      {:ok, %{num_rows: 1}} -> get_room(room_id)
      {:ok, %{num_rows: 0}} -> miss_after_overlay_clear(room_id)
      {:error, error} -> storage_error(error, :activate_as_host)
    end
  end
end
