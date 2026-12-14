defmodule WorldWeb.Plugs.DevGuestLogin do
  @moduledoc """
  Same-origin login for the loopback Web Guest room stack. Auth still owns
  credential validation, rate limits and token issuance. This is not a proxy
  for any other method, path, upstream host, or request header.
  """

  @behaviour Plug
  import Plug.Conn

  alias Plug.Conn.Utils

  @path "/api/v1/auth/login"
  @origin "http://127.0.0.1:4103"
  @upstream "http://auth:4002" <> @path
  @max_input 8 * 1024
  @max_output 32 * 1024

  @impl true
  def init(opts), do: opts

  @impl true
  def call(%Plug.Conn{method: "POST", request_path: @path} = conn, _opts) do
    cond do
      Application.get_env(:world, :dev_guest_login) != true ->
        reply(conn, 404, "not_found")

      get_req_header(conn, "origin") not in [[], [@origin]] ->
        reply(conn, 403, "invalid_origin")

      conn.query_string != "" ->
        reply(conn, 400, "invalid_login_request")

      not json?(get_req_header(conn, "content-type")) ->
        reply(conn, 415, "expected_json")

      true ->
        read_login(conn)
    end
  end

  def call(conn, _opts), do: conn

  defp read_login(conn) do
    case read_body(conn, length: @max_input, read_length: @max_input + 1, read_timeout: 2_000) do
      {:ok, body, conn} when byte_size(body) <= @max_input ->
        with {:ok, params} <- Jason.decode(body),
             {:ok, login} <- login_fields(params) do
          forward(conn, login)
        else
          _ -> reply(conn, 400, "invalid_login_request")
        end

      {status, _body, conn} when status in [:ok, :more] ->
        reply(conn, 413, "login_request_too_large")

      {:error, _reason} ->
        reply(conn, 400, "invalid_login_request")
    end
  end

  defp login_fields(%{"identifier" => id, "password" => password} = params)
       when is_binary(id) and is_binary(password) do
    options = Map.drop(params, ["identifier", "password"])

    case options do
      %{"remember_me" => remember} when map_size(options) == 1 and is_boolean(remember) ->
        {:ok, params}

      options when map_size(options) == 0 ->
        {:ok, params}

      _ ->
        :error
    end
  end

  defp login_fields(_), do: :error

  defp forward(conn, login) do
    # Do not log request/response data or pass through cookies, authorization,
    # forwarding headers, or redirects. Auth sees this edge as the peer IP.
    case Req.post(@upstream,
           json: login,
           raw: true,
           compressed: false,
           redirect: false,
           retry: false,
           finch: [
             conn_opts: [transport_opts: [timeout: 2_000]],
             pool_timeout: 2_000,
             receive_timeout: 5_000,
             request_timeout: 5_000
           ],
           into: &bounded_response/2
         ) do
      {:ok, %Req.Response{status: status, body: body} = response}
      when status in [200, 401, 429] and is_binary(body) and byte_size(body) <= @max_output ->
        with true <- json?(Req.Response.get_header(response, "content-type")),
             true <- Req.Response.get_header(response, "content-encoding") in [[], ["identity"]],
             {:ok, value} when is_map(value) <- Jason.decode(body) do
          conn
          |> put_retry_after(response)
          |> send_json(status, body)
        else
          _ -> reply(conn, 502, "auth_unavailable")
        end

      _ ->
        reply(conn, 502, "auth_unavailable")
    end
  end

  defp bounded_response({:data, chunk}, {req, resp}) do
    if byte_size(resp.body) + byte_size(chunk) <= @max_output do
      {:cont, {req, %{resp | body: resp.body <> chunk}}}
    else
      {:halt, {req, %{resp | body: :too_large}}}
    end
  end

  defp json?([type]),
    do: match?({:ok, "application", "json", _}, Utils.media_type(type))

  defp json?(_), do: false

  defp put_retry_after(conn, %Req.Response{status: 429} = response) do
    case Req.Response.get_header(response, "retry-after") do
      [seconds] ->
        case Integer.parse(seconds) do
          {n, ""} when n >= 0 -> put_resp_header(conn, "retry-after", Integer.to_string(n))
          _ -> conn
        end

      _ ->
        conn
    end
  end

  defp put_retry_after(conn, _response), do: conn

  defp reply(conn, status, code), do: send_json(conn, status, Jason.encode!(%{error: code}))

  defp send_json(conn, status, body) do
    conn
    |> put_resp_header("cache-control", "no-store")
    |> put_resp_header("x-content-type-options", "nosniff")
    |> put_resp_content_type("application/json")
    |> send_resp(status, body)
    |> halt()
  end
end
