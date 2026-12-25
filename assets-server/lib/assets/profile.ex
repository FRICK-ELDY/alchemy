defmodule Assets.Profile do
  @moduledoc """
  Account-scoped profile persistence domain (`equipped_avatar`, s-1155).

  Guarantees:
  - `put_equipped_avatar/2` verifies fail-closed that `drive_node_id` exists (`:not_found`),
    belongs to `owner_sub` (`:forbidden`), resolves as a valid avatar Prefab containing an
    `AvatarRoot` (`kind = 46`) with at least one referenced blob (`:invalid_avatar_prefab`),
    and that `owner_sub` holds a valid `BlobGrant` for the payload and every referenced
    `blake3` (`:no_grant`) before atomically upserting the account pointer.
  - `get_equipped_avatar/2` re-validates ownership, avatar Prefab integrity, CAS presence,
    and every `BlobGrant` on read; deleted nodes, revoked grants, or invalid/corrupted
    prefabs fail closed to `{:ok, nil}` so unowned or broken avatars are never returned.
  - When `room_id` is supplied to `get_equipped_avatar/2`, issues a short-lived
    `Assets.SpawnTicket` covering all resolved `blake3`s (invalid `room_id` → `{:error, :invalid_room_id}`).
  - `delete_equipped_avatar/1` is idempotent and clears the equipped avatar back to default.

  Non-guarantees:
  - Unauthenticated / anonymous equipped avatar persistence.
  - Cross-operator federation license verification or multiple avatar presets.
  """

  import Ecto.Query

  alias Assets.Drive
  alias Assets.Drive.Node
  alias Assets.Profile.EquippedAvatar
  alias Assets.Repo
  alias Assets.SpawnTicket

  @avatar_root_component_kind 46
  @avatar_asset_uri_prop_key 4600
  @alch_blob_uri_re ~r/^alch:\/\/[^\/\s]*\/blob\/([0-9a-fA-F]{64})$/

  @type resolved_equipped :: %{
          drive_node_id: String.t(),
          updated_at: DateTime.t(),
          node: Node.t(),
          blake3s: [String.t()],
          blobs: [map()],
          subtree: map() | nil,
          spawn_ticket: String.t() | nil,
          expires_in: pos_integer() | nil
        }

  @doc """
  Fetch and fail-closed validate the account's currently equipped avatar.

  Returns `{:ok, nil}` when unset or when the saved DriveNode was deleted, lost a
  `BlobGrant`, lost CAS bytes, or is no longer a valid avatar Prefab.
  """
  @spec get_equipped_avatar(String.t(), String.t() | nil) ::
          {:ok, resolved_equipped() | nil} | {:error, atom()}
  def get_equipped_avatar(owner_sub, room_id \\ nil)

  def get_equipped_avatar(owner_sub, room_id) when is_binary(owner_sub) and owner_sub != "" do
    case Repo.get(EquippedAvatar, owner_sub) do
      nil ->
        {:ok, nil}

      %EquippedAvatar{} = record ->
        resolve_equipped_for_read(owner_sub, record, room_id)
    end
  end

  def get_equipped_avatar(_, _), do: {:ok, nil}

  @doc """
  Validate ownership, avatar Prefab structure, and all `BlobGrant`s, then atomically
  upsert `owner_sub`'s equipped avatar pointer.
  """
  @spec put_equipped_avatar(String.t(), String.t()) ::
          {:ok, resolved_equipped()}
          | {:error,
             :drive_node_id_required
             | :not_found
             | :forbidden
             | :no_grant
             | :cas_missing
             | :unsupported_kind
             | :invalid_prefab
             | :invalid_avatar_prefab
             | Ecto.Changeset.t()}
  def put_equipped_avatar(owner_sub, drive_node_id)
      when is_binary(owner_sub) and owner_sub != "" and is_binary(drive_node_id) and
             drive_node_id != "" do
    with :ok <- assert_drive_node_owned(owner_sub, drive_node_id),
         {:ok, resolved} <- resolve_and_validate_avatar_prefab(owner_sub, drive_node_id),
         {:ok, record} <- upsert_equipped_record(owner_sub, drive_node_id) do
      {:ok, build_resolved_map(record, resolved, nil, nil)}
    end
  end

  def put_equipped_avatar(_owner_sub, _drive_node_id), do: {:error, :drive_node_id_required}

  @doc """
  Clear `owner_sub`'s equipped avatar (revert to default avatar). Idempotent.
  """
  @spec delete_equipped_avatar(String.t()) :: :ok
  def delete_equipped_avatar(owner_sub) when is_binary(owner_sub) and owner_sub != "" do
    from(e in EquippedAvatar, where: e.owner_sub == ^owner_sub)
    |> Repo.delete_all()

    :ok
  end

  def delete_equipped_avatar(_), do: :ok

  # ---------------------------------------------------------------------------
  # Private
  # ---------------------------------------------------------------------------

  defp assert_drive_node_owned(owner_sub, drive_node_id) do
    case Repo.get(Node, drive_node_id) do
      nil -> {:error, :not_found}
      %Node{owner_sub: ^owner_sub} -> :ok
      %Node{} -> {:error, :forbidden}
    end
  end

  defp resolve_and_validate_avatar_prefab(owner_sub, drive_node_id) do
    with {:ok, resolved} <- Drive.resolve_for_take_out(owner_sub, drive_node_id),
         :ok <- validate_avatar_prefab(resolved) do
      {:ok, resolved}
    end
  end

  defp validate_avatar_prefab(%{node: %Node{kind: "prefab"}, blobs: blobs, subtree: subtree})
       when is_list(blobs) and blobs != [] and is_map(subtree) do
    components = Map.get(subtree, "components", [])

    has_avatar_root =
      is_list(components) and
        Enum.any?(components, &valid_avatar_root_component?/1)

    if has_avatar_root do
      :ok
    else
      {:error, :invalid_avatar_prefab}
    end
  end

  defp validate_avatar_prefab(_), do: {:error, :invalid_avatar_prefab}

  defp valid_avatar_root_component?(%{
         "kind" => @avatar_root_component_kind,
         "enabled" => true,
         "props" => props
       })
       when is_list(props) do
    Enum.any?(props, fn
      %{"prop_key" => @avatar_asset_uri_prop_key, "type" => "bytes", "value" => b64}
      when is_binary(b64) ->
        case Base.decode64(b64) do
          {:ok, uri} -> Regex.match?(@alch_blob_uri_re, String.trim(uri))
          :error -> false
        end

      _ ->
        false
    end)
  end

  defp valid_avatar_root_component?(_), do: false

  defp resolve_equipped_for_read(owner_sub, %EquippedAvatar{} = record, room_id) do
    case resolve_and_validate_avatar_prefab(owner_sub, record.drive_node_id) do
      {:ok, resolved} ->
        attach_optional_spawn_ticket(owner_sub, record, resolved, room_id)

      {:error, reason}
      when reason in [
             :not_found,
             :no_grant,
             :cas_missing,
             :unsupported_kind,
             :invalid_prefab,
             :invalid_avatar_prefab
           ] ->
        {:ok, nil}

      {:error, _} ->
        {:ok, nil}
    end
  end

  defp attach_optional_spawn_ticket(_owner_sub, record, resolved, nil) do
    {:ok, build_resolved_map(record, resolved, nil, nil)}
  end

  defp attach_optional_spawn_ticket(_owner_sub, record, resolved, "") do
    {:ok, build_resolved_map(record, resolved, nil, nil)}
  end

  defp attach_optional_spawn_ticket(owner_sub, record, resolved, room_id)
       when is_binary(room_id) do
    blake3s = extract_unique_blake3s(resolved.blobs)

    case SpawnTicket.issue_for_grantee(owner_sub, room_id, blake3s) do
      {:ok, token, ttl} ->
        {:ok, build_resolved_map(record, resolved, token, ttl)}

      {:error, :no_grant} ->
        {:ok, nil}

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp upsert_equipped_record(owner_sub, drive_node_id) do
    now = DateTime.utc_now()

    changeset =
      EquippedAvatar.changeset(%EquippedAvatar{}, %{
        owner_sub: owner_sub,
        drive_node_id: drive_node_id
      })

    Repo.insert(
      changeset,
      on_conflict: [set: [drive_node_id: drive_node_id, updated_at: now]],
      conflict_target: :owner_sub,
      returning: true
    )
  end

  defp build_resolved_map(record, resolved, spawn_ticket, expires_in) do
    %{
      drive_node_id: record.drive_node_id,
      updated_at: record.updated_at,
      node: resolved.node,
      blake3s: extract_unique_blake3s(resolved.blobs),
      blobs: resolved.blobs,
      subtree: Map.get(resolved, :subtree),
      spawn_ticket: spawn_ticket,
      expires_in: expires_in
    }
  end

  defp extract_unique_blake3s(blobs) do
    blobs
    |> Enum.map(& &1.blake3)
    |> Enum.uniq()
  end
end
