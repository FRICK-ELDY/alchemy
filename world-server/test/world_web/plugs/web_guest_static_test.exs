defmodule WorldWeb.Plugs.WebGuestStaticTest do
  use WorldWeb.ConnCase, async: false

  alias World.TestWebGuestStaticDir
  alias WorldWeb.Plugs.WebGuestStatic

  @moduletag :web_guest_static

  setup do
    root =
      case TestWebGuestStaticDir.resolve() do
        {:ok, dir} -> dir
        {:error, message} -> raise message
      end

    previous = Application.get_env(:world, :web_guest_static_dir)
    Application.put_env(:world, :web_guest_static_dir, root)

    on_exit(fn ->
      Application.put_env(:world, :web_guest_static_dir, previous)
    end)

    %{root: root}
  end

  test "GET / serves index with x015e headers", %{conn: conn} do
    conn = get(conn, "/")
    assert conn.status == 200

    assert get_resp_header(conn, "content-security-policy") == [
             WebGuestStatic.csp_value()
           ]

    assert get_resp_header(conn, "cross-origin-opener-policy") == ["same-origin"]
    assert get_resp_header(conn, "cross-origin-embedder-policy") == ["require-corp"]
    assert get_resp_header(conn, "cache-control") == ["no-store"]
    assert conn.resp_body =~ "shell.js" or conn.resp_body =~ "alchemy"
  end

  test "HEAD / serves index headers for curl -sI smoke", %{conn: conn} do
    conn = head(conn, "/")
    assert conn.status == 200

    assert get_resp_header(conn, "content-security-policy") == [
             WebGuestStatic.csp_value()
           ]
  end

  test "CSP lockstep with _headers file", %{root: root} do
    headers = File.read!(Path.join(root, "_headers"))

    assert [_, csp_file] =
             Regex.run(
               ~r/^[[:space:]]*Content-Security-Policy:[[:space:]]*(.+)$/m,
               headers
             )

    assert String.trim(csp_file) == WebGuestStatic.csp_value()
  end

  test "reserved API paths are not served as static", %{conn: conn} do
    conn = get(conn, "/health")
    # HealthController still owns /health (JSON), not a static miss.
    assert conn.status in [200, 503]

    refute get_resp_header(conn, "content-security-policy") == [
             WebGuestStatic.csp_value()
           ]
  end

  test "path traversal segments are ignored", %{conn: conn} do
    conn = get(conn, "/../config/config.exs")
    # Either fall through (no halt) or 404 from router — never leak repo files.
    refute conn.status == 200 and String.contains?(conn.resp_body || "", "ecto_repos")
  end
end
