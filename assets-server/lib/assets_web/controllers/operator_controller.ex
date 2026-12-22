defmodule AssetsWeb.OperatorController do
  @moduledoc """
  Unauthenticated pre-connect operator metadata endpoint (`GET /api/v1/operator`, s-966).

  ## Guarantees

  - Returns `200` with strictly the four public fields (`schema_version`, `operator_id`,
    `display_name`, `handle_domain`) when operator settings are configured.
  - Returns `404` with `errors.code == "operator_not_configured"` when operator settings
    are unset.
  - Never includes user lists, internal service URLs, secrets, or `verified` / official
    endorsement flags.

  ## Non-guarantees

  - Mechanical DNS or domain ownership proof.
  """

  use AssetsWeb, :controller

  alias Assets.Operator

  @schema_version 1

  @doc """
  Returns public self-declared operator metadata or `404` when unconfigured.
  """
  @spec show(Plug.Conn.t(), map()) :: Plug.Conn.t()
  def show(conn, _params) do
    case Operator.info() do
      %{operator_id: id, display_name: name, handle_domain: domain} ->
        json(conn, %{
          schema_version: @schema_version,
          operator_id: id,
          display_name: name,
          handle_domain: domain
        })

      nil ->
        conn
        |> put_status(:not_found)
        |> json(%{
          errors: %{
            code: "operator_not_configured",
            detail: "operator not configured"
          }
        })
    end
  end
end
