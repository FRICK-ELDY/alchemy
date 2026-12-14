defmodule AuthWeb.Plugs.Cors do
  @moduledoc """
  x0167: fail-closed CORS for official Guest Origins.

  When `:auth, :cors_origins` is empty / unset (`AUTH_CORS_ORIGINS`), this plug
  does not emit ACAO headers (curl / server-to-server unchanged).
  When set, only exact Origin matches are allowed — never `*`.
  """

  @behaviour Plug

  import Plug.Conn

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    origins = Application.get_env(:auth, :cors_origins, [])

    cond do
      origins == [] ->
        conn

      true ->
        origin = conn |> get_req_header("origin") |> List.first()

        cond do
          is_binary(origin) and origin in origins ->
            conn
            |> put_resp_header("access-control-allow-origin", origin)
            |> put_resp_header("vary", "Origin")
            |> put_resp_header(
              "access-control-allow-methods",
              "GET, POST, OPTIONS"
            )
            |> put_resp_header(
              "access-control-allow-headers",
              "content-type, authorization"
            )
            |> put_resp_header("access-control-max-age", "600")
            |> maybe_preflight()

          conn.method == "OPTIONS" and is_binary(origin) ->
            conn
            |> put_resp_header("vary", "Origin")
            |> send_resp(403, "")
            |> halt()

          true ->
            conn
        end
    end
  end

  defp maybe_preflight(%Plug.Conn{method: "OPTIONS"} = conn) do
    conn
    |> send_resp(204, "")
    |> halt()
  end

  defp maybe_preflight(conn), do: conn
end
