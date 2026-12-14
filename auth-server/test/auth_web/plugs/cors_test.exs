defmodule AuthWeb.Plugs.CorsTest do
  use AuthWeb.ConnCase, async: false

  setup do
    previous = Application.get_env(:auth, :cors_origins)

    on_exit(fn ->
      Application.put_env(:auth, :cors_origins, previous)
    end)

    :ok
  end

  test "CORS off when allowlist empty", %{conn: conn} do
    Application.put_env(:auth, :cors_origins, [])
    conn = conn |> put_req_header("origin", "http://127.0.0.1:4103") |> get("/health")
    assert get_resp_header(conn, "access-control-allow-origin") == []
  end

  test "allowed Origin gets ACAO", %{conn: conn} do
    Application.put_env(:auth, :cors_origins, ["http://127.0.0.1:4103"])

    conn =
      conn
      |> put_req_header("origin", "http://127.0.0.1:4103")
      |> get("/health")

    assert get_resp_header(conn, "access-control-allow-origin") == ["http://127.0.0.1:4103"]
  end

  test "OPTIONS preflight for allowed Origin is 204", %{conn: conn} do
    Application.put_env(:auth, :cors_origins, ["http://127.0.0.1:4103"])

    conn =
      conn
      |> put_req_header("origin", "http://127.0.0.1:4103")
      |> put_req_header("access-control-request-method", "POST")
      |> options("/api/v1/auth/login")

    assert conn.status == 204
    assert get_resp_header(conn, "access-control-allow-origin") == ["http://127.0.0.1:4103"]
  end

  test "OPTIONS for foreign Origin is 403", %{conn: conn} do
    Application.put_env(:auth, :cors_origins, ["http://127.0.0.1:4103"])

    conn =
      conn
      |> put_req_header("origin", "https://evil.example")
      |> put_req_header("access-control-request-method", "POST")
      |> options("/api/v1/auth/login")

    assert conn.status == 403
  end

  test "foreign Origin on GET has no ACAO", %{conn: conn} do
    Application.put_env(:auth, :cors_origins, ["http://127.0.0.1:4103"])

    conn =
      conn
      |> put_req_header("origin", "https://evil.example")
      |> get("/health")

    assert get_resp_header(conn, "access-control-allow-origin") == []
  end
end
