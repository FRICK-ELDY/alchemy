defmodule WorldWeb.Plugs.DevGuestLoginTest do
  use ExUnit.Case, async: false

  import ExUnit.CaptureLog
  import Plug.Conn
  import Plug.Test

  alias WorldWeb.Endpoint
  alias WorldWeb.Plugs.DevGuestLogin

  @path "/api/v1/auth/login"
  @origin "http://127.0.0.1:4103"
  @login %{"identifier" => "edge-account", "password" => "edge-password", "remember_me" => false}

  setup do
    old_config = Application.get_env(:world, :dev_guest_login)
    old_req = Req.default_options()
    Req.default_options(plug: {Req.Test, __MODULE__})
    Application.put_env(:world, :dev_guest_login, true)

    on_exit(fn ->
      Application.put_env(:world, :dev_guest_login, old_config)
      Req.default_options(old_req)
    end)
  end

  test "disabled unless explicitly enabled, even with a malformed body" do
    Application.put_env(:world, :dev_guest_login, "true")
    response = request("{")
    assert response.status == 404
    assert response.halted
  end

  test "leaves every other method and path untouched" do
    for {method, path} <- [
          {"GET", @path},
          {"OPTIONS", @path},
          {"POST", @path <> "/"},
          {"POST", "/api/v1/auth/refresh"}
        ] do
      conn = conn(method, path, "")
      assert DevGuestLogin.call(conn, []) == conn
    end
  end

  test "forwards only fixed JSON login to Auth, with no credential or token logging" do
    Req.Test.expect(__MODULE__, fn conn ->
      assert conn.method == "POST"
      assert conn.host == "auth"
      assert conn.port == 4002
      assert conn.request_path == @path
      assert conn.body_params == @login
      assert conn.query_string == ""

      for header <- ~w(origin cookie authorization x-forwarded-for) do
        assert get_req_header(conn, header) == []
      end

      conn
      |> put_resp_header("set-cookie", "not-from-world=1")
      |> Req.Test.json(%{access_token: "mock-access-token"})
    end)

    log =
      capture_log(fn ->
        response =
          login_conn(Jason.encode!(@login))
          |> put_req_header("cookie", "guest=value")
          |> put_req_header("authorization", "Bearer value")
          |> put_req_header("x-forwarded-for", "198.51.100.1")
          |> Endpoint.call([])

        assert response.status == 200
        assert Jason.decode!(response.resp_body) == %{"access_token" => "mock-access-token"}
        assert get_resp_header(response, "set-cookie") == []
        assert get_resp_header(response, "cache-control") == ["no-store"]
      end)

    refute log =~ "edge-account"
    refute log =~ "edge-password"
    refute log =~ "mock-access-token"
  end

  test "the real Finch adapter accepts the configured timeouts and streams the JSON response" do
    test = self()

    upstream = fn conn, _opts ->
      {:ok, body, conn} = read_body(conn)
      send(test, {:upstream_login, Jason.decode!(body)})

      conn
      |> put_resp_content_type("application/json")
      |> send_resp(200, ~s({"access_token":"socket-fixture"}))
    end

    listener = start_supervised!({Bandit, plug: upstream, ip: {127, 0, 0, 1}, port: 0})
    {:ok, {{127, 0, 0, 1}, port}} = ThousandIsland.listener_info(listener)

    # Remap only the destination to the test listener. Keep the actual Finch
    # adapter and the production request options in the execution path.
    route_to_fixture = fn request ->
      assert request.url.host == "auth"
      assert request.url.path == @path
      url = %{request.url | host: "127.0.0.1", port: port, authority: nil}
      %{request | url: url}
    end

    Req.default_options(
      plugins: [&Req.Request.prepend_request_steps(&1, dev_guest_test_origin: route_to_fixture)]
    )

    response = request(Jason.encode!(@login))
    assert response.status == 200
    assert Jason.decode!(response.resp_body) == %{"access_token" => "socket-fixture"}
    assert_receive {:upstream_login, @login}
  end

  test "rejects oversized, non-JSON, malformed and cross-origin requests before forwarding" do
    assert request(String.duplicate("x", 8 * 1024 + 1)).status == 413
    assert request("{").status == 400
    assert request(Jason.encode!(Map.put(@login, "url", "ignored"))).status == 400
    assert request(Jason.encode!(Map.put(@login, "remember_me", "false"))).status == 400

    body = Jason.encode!(@login)
    assert request(body, @path <> "?target=unexpected").status == 400
    assert request(body, @path, "https://other.example").status == 403
    assert request(body, @path, @origin, "text/plain").status == 415
  end

  test "preserves Auth's failed login and rate limit status and retry-after" do
    for status <- [401, 429] do
      Req.Test.expect(__MODULE__, fn conn ->
        conn
        |> put_status(status)
        |> put_resp_header("retry-after", "7")
        |> Req.Test.json(%{errors: %{detail: "denied"}})
      end)

      response = request(Jason.encode!(@login))
      assert response.status == status
      assert Jason.decode!(response.resp_body) == %{"errors" => %{"detail" => "denied"}}
      assert get_resp_header(response, "retry-after") == if(status == 429, do: ["7"], else: [])
    end
  end

  test "stops reading an oversized upstream response without returning partial data" do
    Req.Test.expect(__MODULE__, fn conn ->
      conn =
        conn
        |> put_resp_content_type("application/json")
        |> send_chunked(200)

      {:ok, conn} = chunk(conn, ~s({"data":") <> String.duplicate("a", 16 * 1024))
      {:ok, conn} = chunk(conn, String.duplicate("b", 16 * 1024) <> ~s("}))
      conn
    end)

    response = request(Jason.encode!(@login))
    assert response.status == 502
    assert Jason.decode!(response.resp_body) == %{"error" => "auth_unavailable"}
  end

  test "never follows redirects or retries a credential submission" do
    Req.Test.expect(__MODULE__, fn conn ->
      conn
      |> put_resp_header("location", "http://another.example/")
      |> send_resp(307, "")
    end)

    assert request(Jason.encode!(@login)).status == 502

    Req.Test.expect(__MODULE__, fn conn ->
      Req.Test.transport_error(conn, :timeout)
    end)

    assert request(Jason.encode!(@login)).status == 502
  end

  defp login_conn(body, path \\ @path, origin \\ @origin, type \\ "application/json") do
    conn(:post, path, body)
    |> put_req_header("content-type", type)
    |> put_req_header("origin", origin)
  end

  defp request(body, path \\ @path, origin \\ @origin, type \\ "application/json") do
    body |> login_conn(path, origin, type) |> Endpoint.call([])
  end
end
