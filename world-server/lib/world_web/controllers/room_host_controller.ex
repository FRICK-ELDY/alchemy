defmodule WorldWeb.RoomHostController do
  @moduledoc """
  Room host succession and host attestation HTTP API (`handover`, `accept_handover`,
  `takeover`, `create_host_key`).

  Guarantees:
  - Handover / accept / takeover enforce caller identity, content-rating gate, and
    domain CAS error normalization (`:handover_conflict`, `:takeover_conflict`, etc.).
  - `create_host_key/2` requires a host-role Room Token + `cnf.spk` HTTP PoP and
    activates/renews the host lease before issuing `World.HostAttestation`.

  Non-guarantees: room CRUD, scene mutation, or PlaceRead issuance.
  """

  use WorldWeb, :controller

  import WorldWeb.RoomAuthHelpers,
    only: [
      authorize_content_rating: 2,
      fetch_bearer: 1,
      normalize_room_token_error: 3,
      require_host_token: 2,
      require_http_pop: 2,
      require_room_rating: 2,
      resolve_sub: 2,
      room_session_summary: 2
    ]

  alias World.HostAttestation
  alias World.RoomAccess
  alias World.Rooms
  alias World.Token

  @doc """
  x00a1 / #445: Graceful Handover stage A — nominate candidate (keeps prior host) or
  null → dormant.
  """
  def handover(conn, %{"room_id" => room_id} = params) do
    with {:ok, caller_sub} <- resolve_sub(conn, params),
         {:ok, target_sub} <- parse_handover_target(params),
         # x0146: a minor caller must not steer host succession of an adult-rated room.
         # The nominee's tier is unknown here; it is enforced at accept / Token issue.
         :ok <- require_room_rating(conn, room_id),
         {:ok, room} <-
           room_id
           |> Rooms.handover(caller_sub, target_sub)
           |> normalize_handover_error() do
      json(conn, room_session_summary(room, caller_sub))
    end
  end

  defp parse_handover_target(params) do
    case Map.get(params, "target_sub") do
      nil -> {:ok, nil}
      "" -> {:ok, nil}
      target when is_binary(target) -> {:ok, target}
      _ -> {:error, :invalid_target}
    end
  end

  defp normalize_handover_error({:error, :forbidden_host}), do: {:error, :handover_forbidden}
  defp normalize_handover_error({:error, :conflict}), do: {:error, :handover_conflict}
  defp normalize_handover_error({:error, :not_found}), do: {:error, :room_not_found}
  defp normalize_handover_error(other), do: other

  @doc """
  x00a1 / #308: Handover stage B — candidate accept CAS → claimed host (dormant + claim TTL).
  """
  def accept_handover(conn, %{"room_id" => room_id} = params) do
    with {:ok, caller_sub} <- resolve_sub(conn, params),
         # x0146: gate before the CAS — accept can displace a live host and the summary
         # would otherwise expose an adult-rated room to a minor.
         :ok <- require_room_rating(conn, room_id),
         {:ok, room} <-
           room_id
           |> Rooms.accept_handover(caller_sub)
           |> normalize_accept_handover_error() do
      json(conn, room_session_summary(room, caller_sub))
    end
  end

  defp normalize_accept_handover_error({:error, :forbidden_host}),
    do: {:error, :handover_accept_forbidden}

  defp normalize_accept_handover_error({:error, :conflict}),
    do: {:error, :handover_accept_conflict}

  defp normalize_accept_handover_error({:error, :not_found}), do: {:error, :room_not_found}
  defp normalize_accept_handover_error(other), do: other

  @doc """
  x0080: Manual Takeover CAS while dormant / lease-expired.
  """
  def takeover(conn, %{"room_id" => room_id} = params) do
    with {:ok, caller_sub} <- resolve_sub(conn, params) do
      with {:ok, room} <- Rooms.get(room_id),
           :ok <- RoomAccess.authorize(conn, room.owner_sub, caller_sub, room.visibility),
           :ok <- authorize_content_rating(conn, room.content_rating),
           {:ok, updated} <- Rooms.takeover(room_id, caller_sub) do
        json(conn, room_session_summary(updated, caller_sub))
      else
        {:error, reason} -> normalize_takeover_error(reason)
      end
    end
  end

  defp normalize_takeover_error(:conflict), do: {:error, :takeover_conflict}
  defp normalize_takeover_error(:forbidden_host), do: {:error, :takeover_forbidden}
  defp normalize_takeover_error(:not_found), do: {:error, :room_not_found}

  defp normalize_takeover_error(reason)
       when reason in [
              :invalid_revision,
              :invalid_room_id,
              :storage_error,
              :content_rating_forbidden,
              :ripple_rejected,
              :ripple_verification_failed
            ],
       do: {:error, reason}

  # RoomAccess failures (visibility / lan / auth lookup).
  defp normalize_takeover_error(_reason), do: {:error, :visibility_forbidden}

  @doc """
  x0025: issue HostAttestation JWT. Authorization must be a **host** Room Token.
  """
  def create_host_key(conn, %{"room_id" => room_id} = params) do
    with {:ok, bearer} <- fetch_bearer(conn),
         {:ok, claims} <- Token.verify(bearer),
         :ok <- require_host_token(claims, room_id),
         :ok <- require_http_pop(conn, claims),
         # #308: renew/activate before ensure — first host_keys promotes dormant → live.
         :ok <- Rooms.renew_host_lease(room_id, claims["sub"]),
         :ok <- Rooms.ensure_active_host(room_id, claims["sub"]),
         {:ok, host_pub} <- HostAttestation.decode_host_pub(Map.get(params, "host_pub")),
         {:ok, host_generation} <- Rooms.claim_host_generation(room_id, host_pub) do
      case HostAttestation.generate(room_id, host_pub, claims["sub"], host_generation) do
        {:ok, attestation, ttl} ->
          json(conn, %{
            attestation: attestation,
            expires_in: ttl,
            room_id: room_id,
            host_generation: host_generation,
            token_type: "Bearer"
          })

        {:error, reason} ->
          {:error, {:attestation_issue_failed, reason}}
      end
    else
      {:error, reason} -> normalize_room_token_error(reason, "attestation", [:invalid_host_pub])
    end
  end
end
