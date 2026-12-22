defmodule World.Rooms.Create do
  @moduledoc """
  Room creation and atomic per-owner room quota enforcement (x0028 / x0071 / x0097 / x0146).

  Guarantees:
  - Room creation enforces `max_rooms_per_owner` via a conditional `UPDATE` on `OwnerQuota`
    in the same `:immediate` transaction as the room insert so concurrent creates cannot overshoot.
  - `room_id`, `visibility`, and `content_rating` are validated before starting the write TX.
  - `SQLITE_BUSY` and Repo outage errors map to `:storage_error`; unique constraint conflicts
    map to `:already_exists`.

  Non-guarantees: age-tier authorization for the creator (enforced by the HTTP layer via
  `World.ContentRating.authorize/2`), physical Room deletion, or quota decrement.

  Internal implementation unit for `World.Rooms`; external callers should use `World.Rooms`.
  """

  require Logger

  import Ecto.Query, only: [from: 2]

  import World.Rooms.Internal,
    only: [
      empty_overlay: 0,
      map_create_error: 1,
      storage_error: 2,
      unique_violation?: 1,
      validate_room_id: 1
    ]

  alias World.ContentRating
  alias World.DemoScene
  alias World.Repo
  alias World.Rooms.CatalogPreview
  alias World.Rooms.OwnerQuota
  alias World.Rooms.Room
  alias World.Rooms.RoomKey

  @type room_id :: String.t()
  @type owner_sub :: String.t()
  @type storage_error :: :storage_error

  @doc """
  Create a new room owned by `owner_sub` with initial DemoScene, room key, and quota enforcement.

  Optional `opts` (s-991 / s-992):
  - `:display_name` — optional human-readable title (`nil` or validated string)
  - `:description` — optional short description (`nil` or validated string)
  - `:thumbnail_uri` — optional `alch://` blob URI for catalog thumbnail (`nil` or validated URI)
  """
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
  def create(
        room_id,
        owner_sub,
        visibility \\ "public",
        content_rating \\ "all_ages",
        opts \\ []
      )

  def create(nil, owner_sub, visibility, content_rating, opts),
    do: create(random_room_id(), owner_sub, visibility, content_rating, opts)

  def create(_room_id, owner_sub, _visibility, _content_rating, _opts)
      when not is_binary(owner_sub) or owner_sub == "" do
    {:error, :missing_owner}
  end

  # x0146: `content_rating` is validated here; the age-tier gate for the creator is the
  # caller's job (HTTP layer — `ContentRating.authorize/2`).
  def create(room_id, owner_sub, visibility, content_rating, opts)
      when is_binary(room_id) and is_binary(owner_sub) and is_binary(visibility) and is_list(opts) do
    with :ok <- validate_room_id(room_id),
         {:ok, vis} <- World.Visibility.parse(visibility),
         {:ok, rating} <- ContentRating.parse(content_rating),
         {:ok, display_name} <-
           CatalogPreview.parse_display_name(Keyword.get(opts, :display_name)),
         {:ok, description} <- CatalogPreview.parse_description(Keyword.get(opts, :description)),
         {:ok, thumbnail_uri} <-
           CatalogPreview.parse_thumbnail_uri(Keyword.get(opts, :thumbnail_uri)),
         {:ok, %Room{room_id: id, visibility: stored, wire_cap: wire_cap}} <-
           create_with_owner_quota(
             room_id,
             owner_sub,
             vis,
             rating,
             display_name,
             description,
             thumbnail_uri
           ) do
      {:ok, id, stored, wire_cap}
    else
      {:error, :invalid_room_id} = err ->
        err

      {:error, :invalid_visibility} = err ->
        err

      {:error, :invalid_content_rating} = err ->
        err

      {:error, :invalid_display_name} = err ->
        err

      {:error, :invalid_description} = err ->
        err

      {:error, :invalid_thumbnail_uri} = err ->
        err

      {:error, :owner_room_cap_exceeded} = err ->
        err

      {:error, :already_exists} = err ->
        err

      {:error, :storage_error} = err ->
        err
    end
  end

  def create(_, _, _, _, _), do: {:error, :invalid_room_id}

  defp random_room_id do
    Base.encode16(:crypto.strong_rand_bytes(8), case: :lower)
  end

  # x0097: quota bump + room insert in one TX (assets QuotaLedger pattern).
  # Cheap best-effort hint skips DemoScene/key build on obvious cap reject;
  # conditional UPDATE inside the TX remains the authority. Scene/key material
  # is still built *outside* the write TX so the single-writer lock covers DB
  # only. Mode `:immediate` matches AshSqlite mutate (BEGIN IMMEDIATE).
  defp create_with_owner_quota(
         room_id,
         owner_sub,
         visibility,
         content_rating,
         display_name,
         description,
         thumbnail_uri
       ) do
    case max_rooms_per_owner() do
      {:ok, cap} ->
        if owner_cap_hint_exceeded?(owner_sub, cap) do
          {:error, :owner_room_cap_exceeded}
        else
          attrs =
            new_room_attrs(
              room_id,
              owner_sub,
              visibility,
              content_rating,
              display_name,
              description,
              thumbnail_uri
            )

          commit_create_with_owner_quota(attrs, cap)
        end

      {:error, :invalid_cap} ->
        Logger.error("World.Rooms.create invalid :max_rooms_per_owner (must be pos_integer)")
        {:error, :storage_error}
    end
  rescue
    # Repo stopped / not registered (tests simulate outage before insert).
    e in [RuntimeError, ArgumentError] ->
      storage_error(e, :create)

    # Only SQLITE_BUSY (and message variants). Constraint/unique must not raise here —
    # they return {:error, _} and map to :already_exists via unique_violation?/1.
    e in [Exqlite.Error] ->
      if sqlite_busy_message?(Map.get(e, :message)) do
        storage_error(e, :create)
      else
        reraise e, __STACKTRACE__
      end
  end

  defp sqlite_busy_message?(msg) when is_binary(msg) do
    String.contains?(String.downcase(msg), "busy")
  end

  defp sqlite_busy_message?(_), do: false

  defp commit_create_with_owner_quota(attrs, cap) do
    case Repo.transaction(fn -> create_with_owner_quota!(attrs, cap) end, mode: :immediate) do
      {:ok, %Room{} = room} ->
        {:ok, room}

      {:error, :owner_room_cap_exceeded} ->
        {:error, :owner_room_cap_exceeded}

      {:error, :already_exists} ->
        {:error, :already_exists}

      {:error, :storage_error} ->
        {:error, :storage_error}

      # Ash create failures inside this TX call DataLayer.rollback/2 before
      # returning {:error, _} to the caller — so unique/storage reasons land
      # here as the rollback term (changeset / error class), not via the
      # defensive arm in create_with_owner_quota!/2.
      {:error, error} ->
        map_create_error(error)
    end
  end

  defp create_with_owner_quota!(attrs, cap) do
    owner_sub = attrs.owner_sub
    ensure_owner_quota!(owner_sub)

    case bump_owner_quota(owner_sub, cap) do
      :ok -> :ok
      :cap_exceeded -> Repo.rollback(:owner_room_cap_exceeded)
    end

    case insert_room(attrs) do
      {:ok, %Room{} = room} ->
        room

      # Defensive only: when Ash is already in this TX, create failures abort via
      # Ash.DataLayer.rollback/2 and never return {:error, _} here. Kept so a
      # future non-Ash insert still maps cleanly.
      {:error, error} ->
        if unique_violation?(error) do
          Repo.rollback(:already_exists)
        else
          Logger.error("World.Rooms.create storage failure: #{Exception.message(error)}")
          Repo.rollback(:storage_error)
        end
    end
  end

  defp ensure_owner_quota!(owner_sub) do
    changeset = OwnerQuota.changeset(%OwnerQuota{}, %{owner_sub: owner_sub, room_count: 0})

    case Repo.insert(changeset, on_conflict: :nothing, conflict_target: :owner_sub) do
      {:ok, _} ->
        :ok

      {:error, reason} ->
        Logger.error("World.Rooms.create quota ledger insert failed: #{inspect(reason)}")
        Repo.rollback(:storage_error)
    end
  end

  # Best-effort only: skip expensive attrs when ledger already shows at/over cap.
  # Absent row or under-cap → proceed; TX bump is the real gate.
  defp owner_cap_hint_exceeded?(owner_sub, cap) do
    case Repo.get(OwnerQuota, owner_sub) do
      %OwnerQuota{room_count: count} when is_integer(count) and count >= cap -> true
      _ -> false
    end
  end

  # ensure_owner_quota!/1 just ran in this TX, so n == 0 means at/over cap
  # (missing row would be a bug in ensure — still surfaced as cap_exceeded).
  defp bump_owner_quota(owner_sub, cap) when is_integer(cap) and cap > 0 do
    now = DateTime.utc_now()

    {n, _} =
      from(q in OwnerQuota,
        where: q.owner_sub == ^owner_sub and q.room_count < ^cap
      )
      |> Repo.update_all(inc: [room_count: 1], set: [updated_at: now])

    if n == 1, do: :ok, else: :cap_exceeded
  end

  defp max_rooms_per_owner do
    case Application.get_env(:world, :max_rooms_per_owner, 32) do
      cap when is_integer(cap) and cap > 0 -> {:ok, cap}
      _ -> {:error, :invalid_cap}
    end
  end

  defp new_room_attrs(
         room_id,
         owner_sub,
         visibility,
         content_rating,
         display_name,
         description,
         thumbnail_uri
       ) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    %{
      room_id: room_id,
      owner_sub: owner_sub,
      scene: DemoScene.build(),
      visibility: visibility,
      content_rating: content_rating,
      display_name: display_name,
      description: description,
      thumbnail_uri: thumbnail_uri,
      wire_cap: generate_wire_cap(),
      room_key: RoomKey.generate_room_key_hex(),
      room_key_epoch: 0,
      room_key_rotated_at: now,
      editor_subs: "[]",
      session_overlay: empty_overlay(),
      eligible_host_subs: "[]",
      denied_subs: "[]"
    }
  end

  defp insert_room(attrs) when is_map(attrs) do
    Room.create(attrs)
  end

  # 16 random bytes → 32 hex chars; matches protocol `[A-Za-z0-9_-]+` / ≤64B.
  defp generate_wire_cap do
    Base.encode16(:crypto.strong_rand_bytes(16), case: :lower)
  end
end
