defmodule AssetsWeb.ProfileController do
  @moduledoc """
  Account-scoped profile HTTP surface (`GET/PUT/DELETE /api/v1/profile/equipped_avatar`, s-1155).

  Guarantees:
  - Authenticated (`:user_auth`) and rate-limited (`:rate_limited`, IP × `auth_sub`).
  - `GET`: returns `200 {"equipped_avatar": null}` when unset or fail-closed invalidated
    (deleted node, revoked grant, missing CAS, invalid prefab); returns resolved metadata,
    `blake3s`, `subtree`, and optional `spawn_ticket` when `room_id` is provided.
  - `PUT`: validates ownership, avatar Prefab integrity, and all `BlobGrant`s before
    upserting; rejects non-owner (`403`), missing (`404`), grant loss (`403`), or
    invalid avatar Prefab (`422`).
  - `DELETE`: idempotent `204 No Content` clearing the equipped avatar pointer.

  Non-guarantees:
  - Unauthenticated access or cross-operator federation license validation.
  """

  use AssetsWeb, :controller

  require Logger

  alias Assets.Profile

  @json_body_limit 4_096

  @doc "GET /api/v1/profile/equipped_avatar (optional `?room_id=...` for SpawnTicket)."
  def show_equipped_avatar(conn, _params) do
    conn = Plug.Conn.fetch_query_params(conn)

    room_id =
      case Map.get(conn.query_params, "room_id") do
        id when is_binary(id) and id != "" -> id
        _ -> nil
      end

    case Profile.get_equipped_avatar(conn.assigns.auth_sub, room_id) do
      {:ok, nil} ->
        json(conn, %{equipped_avatar: nil})

      {:ok, equipped} ->
        json(conn, %{equipped_avatar: equipped_json(equipped)})

      {:error, :invalid_room_id} ->
        conn |> put_status(:unprocessable_entity) |> json(%{error: "invalid_room_id"})

      {:error, :blake3s_exceeded} ->
        conn |> put_status(:unprocessable_entity) |> json(%{error: "blake3s_exceeded"})

      {:error, reason} ->
        Logger.warning("profile show_equipped_avatar failed: #{inspect(reason)}")
        conn |> put_status(:unprocessable_entity) |> json(%{error: "spawn_ticket_failed"})
    end
  end

  @doc "PUT /api/v1/profile/equipped_avatar (JSON body with `drive_node_id`)."
  def put_equipped_avatar(conn, _params) do
    with {:ok, body, conn} <- read_json_body(conn),
         {:ok, drive_node_id} <- fetch_drive_node_id(body) do
      render_put_result(conn, Profile.put_equipped_avatar(conn.assigns.auth_sub, drive_node_id))
    else
      {:error, :drive_node_id_required} ->
        conn |> put_status(:unprocessable_entity) |> json(%{error: "drive_node_id_required"})

      {:error, :invalid_json} ->
        conn |> put_status(:bad_request) |> json(%{error: "invalid_json"})
    end
  end

  @doc "DELETE /api/v1/profile/equipped_avatar (idempotent 204)."
  def delete_equipped_avatar(conn, _params) do
    :ok = Profile.delete_equipped_avatar(conn.assigns.auth_sub)
    send_resp(conn, :no_content, "")
  end

  defp render_put_result(conn, {:ok, equipped}) do
    json(conn, %{equipped_avatar: equipped_json(equipped)})
  end

  defp render_put_result(conn, {:error, :not_found}) do
    conn |> put_status(:not_found) |> json(%{error: "not_found"})
  end

  defp render_put_result(conn, {:error, :forbidden}) do
    conn |> put_status(:forbidden) |> json(%{error: "forbidden"})
  end

  defp render_put_result(conn, {:error, :no_grant}) do
    conn |> put_status(:forbidden) |> json(%{error: "no_grant"})
  end

  defp render_put_result(conn, {:error, :cas_missing}) do
    conn |> put_status(:not_found) |> json(%{error: "cas_missing"})
  end

  defp render_put_result(conn, {:error, reason})
       when reason in [:unsupported_kind, :invalid_prefab, :invalid_avatar_prefab] do
    conn |> put_status(:unprocessable_entity) |> json(%{error: Atom.to_string(reason)})
  end

  defp render_put_result(conn, {:error, reason}) do
    Logger.warning("profile put_equipped_avatar failed: #{inspect(reason)}")
    conn |> put_status(:unprocessable_entity) |> json(%{error: "save_failed"})
  end

  defp read_json_body(conn) do
    case Plug.Conn.read_body(conn, length: @json_body_limit) do
      {:ok, body, conn} ->
        case Jason.decode(body) do
          {:ok, map} when is_map(map) -> {:ok, map, conn}
          _ -> {:error, :invalid_json}
        end

      {:more, _, _conn} ->
        {:error, :invalid_json}

      {:error, _} ->
        {:error, :invalid_json}
    end
  end

  defp fetch_drive_node_id(%{"drive_node_id" => id}) when is_binary(id) do
    trimmed = String.trim(id)

    if trimmed != "" and byte_size(trimmed) <= 128 do
      {:ok, trimmed}
    else
      {:error, :drive_node_id_required}
    end
  end

  defp fetch_drive_node_id(_), do: {:error, :drive_node_id_required}

  defp equipped_json(equipped) do
    base = %{
      drive_node_id: equipped.drive_node_id,
      updated_at: DateTime.to_iso8601(equipped.updated_at),
      node: node_json(equipped.node),
      blake3s: equipped.blake3s,
      blobs: Enum.map(equipped.blobs, &blob_ref_json/1)
    }

    base =
      if is_map(equipped.subtree) do
        Map.put(base, :subtree, equipped.subtree)
      else
        base
      end

    case {equipped.spawn_ticket, equipped.expires_in} do
      {token, ttl} when is_binary(token) and is_integer(ttl) ->
        Map.merge(base, %{spawn_ticket: token, expires_in: ttl})

      _ ->
        base
    end
  end

  defp node_json(node) do
    %{
      node_id: node.node_id,
      kind: node.kind,
      name: node.name,
      parent_id: node.parent_id,
      blake3: node.blake3,
      vcs_repo_id: node.vcs_repo_id
    }
  end

  defp blob_ref_json(%{blake3: b3} = blob) do
    base = %{blake3: b3}

    base =
      case Map.get(blob, :local_id) do
        id when is_binary(id) -> Map.put(base, :local_id, id)
        _ -> base
      end

    case Map.get(blob, :trs) do
      %{} = trs -> Map.put(base, :trs, trs)
      _ -> base
    end
  end
end
