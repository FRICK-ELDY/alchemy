defmodule WorldWeb.FederationController do
  @moduledoc """
  A-side authenticated client endpoints for federation exhibits (s-1115) and
  operator-approved external Assets authority allowlist (s-1116).

  Guarantees:
  - Requires authenticated user JWT (`:user_auth` pipeline); never exposes federated
    peer listings or asset authorities on unauthenticated `GET /api/v1/operator`.
  - `index/2` reads exclusively from `World.Federation.ExhibitCache` (ETS) filtered by
    currently active (`receive_exhibits == true`, `suspended == false`) ledger peers.
  - `asset_authorities/2` returns only re-validated public DNS authorities (`scheme: "https"`)
    from active (`allow_external_assets == true`, `suspended == false`) ledger peers,
    defaulting to `[]`.
  - Zero outbound HTTP calls on request paths; peer outages never delay responses.
  """

  use WorldWeb, :controller

  alias World.Federation

  def index(conn, _params) do
    exhibits = Federation.list_active_exhibits()
    json(conn, %{exhibits: exhibits})
  end

  def asset_authorities(conn, _params) do
    authorities = Federation.list_allowed_asset_authorities()
    json(conn, %{authorities: authorities})
  end
end
