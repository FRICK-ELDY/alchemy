defmodule World.Rooms.RoomKey.PolicyRotate do
  @moduledoc """
  Policy-driven Room key rotations: social relation revoke, visibility narrowing,
  and content-rating promotion (x00a0 / x00d7 / x0147).

  Guarantees: visibility narrowing and content-rating promotion atomically update
  policy columns and bump `room_key_epoch` in one CAS; relation revokes rotate
  social-visibility rooms with optional `World.RelationEvents` idempotency.

  Non-guarantees: kick deny-list updates, periodic due sweeps, or HTTP age-tier checks.

  Internal implementation unit for `World.Rooms.RoomKey`; external callers should use
  `World.Rooms` or `World.Rooms.RoomKey`.
  """

  require Logger

  import Ecto.Query, only: [from: 2]

  import World.Rooms.Internal,
    only: [
      get_room: 1,
      owner_matches: 2,
      set_visibility_only: 2,
      storage_error: 2
    ]

  alias World.ContentRating
  alias World.RelationEvents
  alias World.Rooms.Room
  alias World.Rooms.RoomKey
  alias World.Rooms.RoomKeyGrace
  alias World.Verifier
  alias World.Visibility

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @rotate_cas_attempts 8

  @doc """
  x00a0 / x00d7: after auth friendship/follow revoke, rotate social-visibility rooms owned by
  `affected_owner_subs` (defaults to either party). Optional `event_id` is recorded **after**
  a successful rotate batch (so 503 / partial failure stays retriable); already-recorded ids
  return `{:ok, :already_applied}`. Idempotent “epoch が二重に進まない” holds **only after
  record succeeds**; check-then-act races before record may over-rotate (safe). Mid-batch
  storage failure leaves the event unrecorded — auth outbox retry closes the rest.
  """
  @spec rotate_for_relation_change(owner_sub(), owner_sub()) ::
          {:ok,
           [%{room_id: room_id(), room_key_epoch: non_neg_integer() | :noop}] | :already_applied}
          | {:error, storage_error()}
  def rotate_for_relation_change(sub_a, sub_b), do: rotate_for_relation_change(sub_a, sub_b, [])

  @spec rotate_for_relation_change(owner_sub(), owner_sub(), keyword()) ::
          {:ok,
           [%{room_id: room_id(), room_key_epoch: non_neg_integer() | :noop}] | :already_applied}
          | {:error, storage_error()}
  def rotate_for_relation_change(sub_a, sub_b, opts)
      when is_binary(sub_a) and sub_a != "" and is_binary(sub_b) and sub_b != "" and is_list(opts) do
    owners = relation_affected_owners(opts, sub_a, sub_b)
    event_id = Keyword.get(opts, :event_id)
    rotate_relation_if_new(event_id, owners)
  end

  def rotate_for_relation_change(_, _, _), do: {:ok, []}

  defp relation_affected_owners(opts, sub_a, sub_b) do
    case Keyword.get(opts, :affected_owner_subs) do
      list when is_list(list) and list != [] ->
        list
        |> Enum.filter(&(is_binary(&1) and &1 != ""))
        |> Enum.uniq()

      _ ->
        [sub_a, sub_b]
    end
  end

  defp rotate_relation_if_new(event_id, owners) do
    case RelationEvents.applied?(event_id) do
      true -> {:ok, :already_applied}
      {:error, :storage_error} -> {:error, :storage_error}
      false -> rotate_and_record(event_id, owners)
    end
  end

  defp rotate_and_record(event_id, owners) do
    case rotate_social_rooms_for_owners(owners) do
      {:ok, rotated} -> record_relation_event(event_id, rotated)
      {:error, _} = err -> err
    end
  end

  defp record_relation_event(event_id, rotated) do
    case RelationEvents.record(event_id) do
      :ok ->
        {:ok, rotated}

      :already_applied ->
        # Concurrent deliver finished recording; rotate work already done this call.
        {:ok, rotated}

      {:error, :storage_error} ->
        # Leave unrecorded so auth retry can close; may over-rotate.
        {:error, :storage_error}
    end
  end

  defp rotate_social_rooms_for_owners([]), do: {:ok, []}

  defp rotate_social_rooms_for_owners(owners) when is_list(owners) do
    query =
      from r in Room,
        where: r.owner_sub in ^owners

    try do
      rooms = World.Repo.all(query)

      rooms
      |> Enum.filter(&Visibility.needs_social?(&1.visibility))
      |> Enum.reduce_while([], &accumulate_relation_rotate/2)
      |> finalize_relation_rotate()
    rescue
      error -> storage_error(error, :rotate_for_relation_change)
    end
  end

  # Test inject is compiled only under MIX_ENV=test — absent from prod/dev beams.
  if Mix.env() == :test do
    defp accumulate_relation_rotate(room, acc) do
      case Application.get_env(:world, :relation_rotate_fail_after) do
        n when is_integer(n) and n >= 0 and length(acc) >= n ->
          {:halt, {:error, :storage_error}}

        _ ->
          do_accumulate_relation_rotate(room, acc)
      end
    end
  else
    defp accumulate_relation_rotate(room, acc),
      do: do_accumulate_relation_rotate(room, acc)
  end

  defp do_accumulate_relation_rotate(room, acc) do
    case RoomKey.do_rotate_room_key(room) do
      {:ok, epoch} ->
        {:cont, [%{room_id: room.room_id, room_key_epoch: epoch} | acc]}

      {:error, :storage_error} ->
        # Do not record event_id (caller); auth retry re-runs the batch (over-rotate OK).
        {:halt, {:error, :storage_error}}

      {:error, _} ->
        {:cont, acc}
    end
  end

  defp finalize_relation_rotate({:error, _} = err), do: err
  defp finalize_relation_rotate(list) when is_list(list), do: {:ok, Enum.reverse(list)}

  @doc """
  Visibility narrow + room key rotate in one epoch CAS (x007e). `vis` is an already-parsed,
  narrower-than-current level; the caller (`World.Rooms.set_visibility/3`) owns parsing and
  owner authorization.
  """
  @spec narrow_visibility_with_rotate(Room.t(), String.t()) ::
          {:ok, String.t()} | {:error, storage_error() | :not_found | :invalid_room_id}
  def narrow_visibility_with_rotate(%Room{} = room, vis) when is_binary(vis) do
    cas_visibility_narrow_rotate(room, vis, @rotate_cas_attempts)
  end

  defp cas_visibility_narrow_rotate(_room, _vis, 0) do
    Logger.error("World.Rooms.set_visibility narrow+rotate CAS exhausted")
    {:error, :storage_error}
  end

  defp cas_visibility_narrow_rotate(%Room{} = room, vis, attempts_left) do
    case try_narrow_rotate_once(room, vis) do
      {:ok, _} = ok -> ok
      :conflict -> retry_narrow_after_conflict(room.room_id, vis, attempts_left - 1)
      {:error, error} -> storage_error(error, :set_visibility)
    end
  end

  defp try_narrow_rotate_once(%Room{} = room, vis) do
    expected_epoch = room.room_key_epoch
    new_key = RoomKey.generate_room_key_hex()
    new_epoch = expected_epoch + 1
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    prev_key = room.room_key
    prev_epoch = room.room_key_epoch

    sql = """
    UPDATE rooms
    SET visibility = ?, room_key = ?, room_key_epoch = ?, room_key_rotated_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND room_key_epoch = ?
    """

    case World.Repo.query(sql, [vis, new_key, new_epoch, now, room.room_id, expected_epoch]) do
      {:ok, %{num_rows: 1}} ->
        RoomKeyGrace.put(room.room_id, prev_key, prev_epoch)
        {:ok, vis}

      {:ok, %{num_rows: 0}} ->
        :conflict

      {:error, error} ->
        {:error, error}
    end
  end

  defp retry_narrow_after_conflict(room_id, vis, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{} = fresh} -> continue_narrow_after_conflict(fresh, vis, attempts_left)
      other -> other
    end
  end

  defp continue_narrow_after_conflict(%Room{} = fresh, vis, attempts_left) do
    cond do
      fresh.visibility == vis ->
        {:ok, vis}

      Visibility.narrower?(vis, fresh.visibility) ->
        cas_visibility_narrow_rotate(fresh, vis, attempts_left)

      true ->
        set_visibility_only(fresh, vis)
    end
  end

  @doc """
  x0147: owner **promotes** `content_rating` (stricter band only) and rotates `room_key` /
  `room_key_epoch` in **one** epoch CAS, parking the previous key in `RoomKeyGrace` (same
  mechanics as visibility narrow). Existing Room Token key material is therefore stale;
  re-issue goes through the x0146 AccessGate, which refuses a `"minor"` caller.

  Returns `{:ok, stored_rating, epoch}`. Same rating is **idempotent** (no rotate, current
  epoch); a concurrent promote that already reached `rating` or stricter during CAS retry also
  returns `{:ok, stored, epoch}`. Demotion on the first read is refused with
  `:rating_demote_forbidden`. Does not touch `denied_subs`, the active host lease, or the
  handover candidate.

  Non-guarantee: a host / guest already holding the old key may still open traffic with the
  **previous** key during the host-side prev grace (≈ Token TTL, `RoomKeyGrace` / `room_aead`);
  closing that window for a minor is host-side work (not world).
  """
  @spec promote_content_rating(room_id(), owner_sub(), term()) ::
          {:ok, String.t(), non_neg_integer()}
          | {:error,
             :invalid_room_id
             | :not_found
             | :forbidden_host
             | :invalid_content_rating
             | :rating_demote_forbidden
             | :ripple_rejected
             | :ripple_verification_failed
             | storage_error()}
  def promote_content_rating(room_id, sub, rating) when is_binary(room_id) and is_binary(sub) do
    with {:ok, target} <- ContentRating.parse(rating),
         {:ok, %Room{} = room} <- get_room(room_id),
         :ok <- owner_matches(room, sub),
         :ok <- reject_rating_demote(room.content_rating, target),
         :ok <-
           Verifier.check_ripple(room_id, :ownership, %{
             operation: :promote_content_rating,
             actor_sub: sub,
             owner_sub: room.owner_sub,
             owner_only: true,
             from_content_rating: room.content_rating,
             to_content_rating: target
           }) do
      cas_promote_rating(room, target, @rotate_cas_attempts)
    end
  end

  def promote_content_rating(_, _, _), do: {:error, :invalid_room_id}

  defp reject_rating_demote(current, target) when current == target, do: :ok

  defp reject_rating_demote(current, target) do
    if ContentRating.promotion?(current, target),
      do: :ok,
      else: {:error, :rating_demote_forbidden}
  end

  defp cas_promote_rating(_room, _target, 0) do
    Logger.error("World.Rooms.promote_content_rating CAS exhausted")
    {:error, :storage_error}
  end

  defp cas_promote_rating(%Room{content_rating: current} = room, target, _attempts_left)
       when current == target,
       do: {:ok, target, room.room_key_epoch}

  defp cas_promote_rating(%Room{} = room, target, attempts_left) do
    if ContentRating.promotion?(room.content_rating, target) do
      case try_promote_rating_once(room, target) do
        {:ok, epoch} -> {:ok, target, epoch}
        :conflict -> retry_promote_after_conflict(room.room_id, target, attempts_left - 1)
        {:error, error} -> storage_error(error, :promote_content_rating)
      end
    else
      {:error, :rating_demote_forbidden}
    end
  end

  # A concurrent promote may already have reached `target` or stricter: the caller's goal is
  # met, so succeed with the **stored** rating (never a spurious demote error / CAS exhaustion).
  defp retry_promote_after_conflict(room_id, target, attempts_left) do
    case get_room(room_id) do
      {:ok, %Room{content_rating: current} = fresh} ->
        if ContentRating.rank(current) >= ContentRating.rank(target) do
          {:ok, current, fresh.room_key_epoch}
        else
          cas_promote_rating(fresh, target, attempts_left)
        end

      other ->
        other
    end
  end

  # `content_rating = expected` guards a lost write even if epoch were ever reused.
  defp try_promote_rating_once(%Room{} = room, target) do
    expected_epoch = room.room_key_epoch
    new_key = RoomKey.generate_room_key_hex()
    new_epoch = expected_epoch + 1
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    sql = """
    UPDATE rooms
    SET content_rating = ?, room_key = ?, room_key_epoch = ?, room_key_rotated_at = ?,
        updated_at = CURRENT_TIMESTAMP
    WHERE room_id = ?
      AND room_key_epoch = ?
      AND content_rating = ?
    """

    case World.Repo.query(sql, [
           target,
           new_key,
           new_epoch,
           now,
           room.room_id,
           expected_epoch,
           room.content_rating
         ]) do
      {:ok, %{num_rows: 1}} ->
        RoomKeyGrace.put(room.room_id, room.room_key, expected_epoch)
        {:ok, new_epoch}

      {:ok, %{num_rows: 0}} ->
        :conflict

      {:error, error} ->
        {:error, error}
    end
  end
end
