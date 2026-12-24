defmodule WorldWeb.FederationExportController do
  @moduledoc """
  B-side minimal federated exhibit export endpoint (s-1115).

  Protected exclusively by `WorldWeb.Plugs.FederationS2S` and IP rate limiting.
  Returns strictly the minimal 8-field exhibit catalog for `public` + `all_ages` +
  `allow_federated_exhibit == true` rooms.
  """

  use WorldWeb, :controller

  alias World.Federation

  def index(conn, _params) do
    case Federation.build_export_payload() do
      {:ok, payload} ->
        json(conn, payload)

      {:error, :operator_unconfigured} ->
        conn
        |> put_status(:service_unavailable)
        |> json(%{error: "operator_unconfigured"})

      {:error, :entry_endpoint_unconfigured} ->
        conn
        |> put_status(:service_unavailable)
        |> json(%{error: "entry_endpoint_unconfigured"})
    end
  end
end
