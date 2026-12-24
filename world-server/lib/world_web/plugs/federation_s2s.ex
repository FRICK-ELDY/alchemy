defmodule WorldWeb.Plugs.FederationS2S do
  @moduledoc """
  Dedicated S2S authentication plug for B-side federated exhibit export (s-1115).

  Guarantees:
  - Strictly separated from `WorldWeb.Plugs.InternalToken` (`/internal/*`) and
    `WorldWeb.Plugs.AuthenticateUser` (user Bearer JWT).
  - Reads `x-alchemy-federation-operator-id` and `x-alchemy-federation-token`, verifies
    against `World.Federation.Ledger.authenticate_inbound_peer/2` (constant-time SHA-256
    hash comparison), and never logs token values.
  - Enforces `suspended == false` and `publish_exhibits == true` fail-closed (403).

  Non-guarantees:
  - Mutual TLS client certificate pinning or OIDC federation identity verification.
  """

  import Plug.Conn
  import Phoenix.Controller

  alias World.Federation.Ledger

  def init(opts), do: opts

  def call(conn, _opts) do
    operator_id = first_header(conn, "x-alchemy-federation-operator-id")
    token = first_header(conn, "x-alchemy-federation-token")

    case Ledger.authenticate_inbound_peer(operator_id, token) do
      {:ok, peer} ->
        assign(conn, :federation_peer, peer)

      {:error, :unauthorized} ->
        conn
        |> put_status(:unauthorized)
        |> json(%{error: "federation_unauthorized"})
        |> halt()

      {:error, :peer_suspended} ->
        conn
        |> put_status(:forbidden)
        |> json(%{error: "federation_peer_suspended"})
        |> halt()

      {:error, :publish_disabled} ->
        conn
        |> put_status(:forbidden)
        |> json(%{error: "federation_publish_disabled"})
        |> halt()
    end
  end

  defp first_header(conn, name) do
    case get_req_header(conn, name) do
      [val | _] -> String.trim(val)
      _ -> nil
    end
  end
end
