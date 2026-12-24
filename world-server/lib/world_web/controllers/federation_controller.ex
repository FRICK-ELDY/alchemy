defmodule WorldWeb.FederationController do
  @moduledoc """
  A-side authenticated client endpoint for listing cached federated exhibits (s-1115).

  Guarantees:
  - Requires authenticated user JWT (`:user_auth` pipeline); never exposes federated
    peer listings on unauthenticated `GET /api/v1/operator`.
  - Reads exclusively from `World.Federation.ExhibitCache` (ETS) filtered by currently
    active (`receive_exhibits == true`, `suspended == false`) ledger peers.
  - Zero outbound HTTP calls on request path; peer outages never delay responses.
  """

  use WorldWeb, :controller

  alias World.Federation

  def index(conn, _params) do
    exhibits = Federation.list_active_exhibits()
    json(conn, %{exhibits: exhibits})
  end
end
