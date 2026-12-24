defmodule Assets.Http.BoundedGetTest do
  use ExUnit.Case, async: true

  alias Assets.Http.BoundedGet

  test "returns body when streamed chunks fit within max_body_bytes" do
    plug = fn conn ->
      conn = Plug.Conn.send_chunked(conn, 200)
      {:ok, conn} = Plug.Conn.chunk(conn, "hello ")
      {:ok, conn} = Plug.Conn.chunk(conn, "world")
      conn
    end

    assert {:ok, %{status: 200, body: "hello world"}} =
             BoundedGet.get("https://example.test/ok",
               max_body_bytes: 11,
               plug: plug
             )
  end

  test "halts streaming and returns :body_too_large when chunks exceed max_body_bytes" do
    plug = fn conn ->
      conn = Plug.Conn.send_chunked(conn, 200)
      {:ok, conn} = Plug.Conn.chunk(conn, "12345")
      {:ok, conn} = Plug.Conn.chunk(conn, "67890")
      {:ok, conn} = Plug.Conn.chunk(conn, "overflow")
      conn
    end

    assert {:error, :body_too_large} =
             BoundedGet.get("https://example.test/too-large",
               max_body_bytes: 10,
               plug: plug
             )
  end

  test "returns empty binary for 0-byte response body" do
    plug = fn conn ->
      Plug.Conn.send_resp(conn, 200, "")
    end

    assert {:ok, %{status: 200, body: ""}} =
             BoundedGet.get("https://example.test/empty",
               max_body_bytes: 10,
               plug: plug
             )
  end

  test "halts immediately on a single chunk exceeding max_body_bytes by 1 byte" do
    plug = fn conn ->
      Plug.Conn.send_resp(conn, 200, "12345678901")
    end

    assert {:error, :body_too_large} =
             BoundedGet.get("https://example.test/single-chunk-overflow",
               max_body_bytes: 10,
               plug: plug
             )
  end

  test "does not follow redirects and returns raw status" do
    plug = fn conn ->
      conn
      |> Plug.Conn.put_resp_header("location", "https://127.0.0.1/secret")
      |> Plug.Conn.send_resp(302, "redirect")
    end

    assert {:ok, %{status: 302, body: "redirect"}} =
             BoundedGet.get("https://example.test/redirect",
               max_body_bytes: 64,
               plug: plug
             )
  end

  test "forwards custom headers and defaults accept-encoding to identity" do
    plug = fn conn ->
      auth = Plug.Conn.get_req_header(conn, "authorization")
      enc = Plug.Conn.get_req_header(conn, "accept-encoding")
      Plug.Conn.send_resp(conn, 200, Enum.join(auth ++ enc, "|"))
    end

    assert {:ok, %{status: 200, body: "Bearer test-token|identity"}} =
             BoundedGet.get("https://example.test/auth",
               headers: [{"authorization", "Bearer test-token"}],
               max_body_bytes: 64,
               plug: plug
             )
  end

  test "returns raw binary without auto-decoding application/json responses" do
    plug = fn conn ->
      conn
      |> Plug.Conn.put_resp_content_type("application/json")
      |> Plug.Conn.send_resp(200, ~s({"keys":[]}))
    end

    assert {:ok, %{status: 200, body: ~s({"keys":[]})}} =
             BoundedGet.get("https://example.test/json",
               max_body_bytes: 64,
               plug: plug
             )
  end

  test "halts oversized non-200 responses with :body_too_large" do
    plug = fn conn ->
      conn = Plug.Conn.send_chunked(conn, 500)
      {:ok, conn} = Plug.Conn.chunk(conn, "error-body-too-long")
      conn
    end

    assert {:error, :body_too_large} =
             BoundedGet.get("https://example.test/500-large",
               max_body_bytes: 10,
               plug: plug
             )
  end

  test "propagates transport errors" do
    plug = fn conn ->
      Req.Test.transport_error(conn, :timeout)
    end

    assert {:error, %Req.TransportError{reason: :timeout}} =
             BoundedGet.get("https://example.test/timeout",
               max_body_bytes: 64,
               plug: plug
             )
  end

  test "real Req.Finch adapter streams within limit and halts on oversized chunked response" do
    {:ok, listen} =
      :gen_tcp.listen(0, [:binary, active: false, reuseaddr: true, ip: {127, 0, 0, 1}])

    {:ok, port} = :inet.port(listen)

    on_exit(fn -> :gen_tcp.close(listen) end)

    server =
      Task.async(fn ->
        # 1st request: within limit
        {:ok, sock1} = :gen_tcp.accept(listen, 5_000)
        {:ok, _req1} = :gen_tcp.recv(sock1, 0, 5_000)

        :ok =
          :gen_tcp.send(
            sock1,
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n" <>
              "5\r\nhello\r\n5\r\nworld\r\n0\r\n\r\n"
          )

        :gen_tcp.close(sock1)

        # 2nd request: exceeds max_body_bytes
        {:ok, sock2} = :gen_tcp.accept(listen, 5_000)
        {:ok, _req2} = :gen_tcp.recv(sock2, 0, 5_000)

        :ok =
          :gen_tcp.send(
            sock2,
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n" <>
              "6\r\n123456\r\n6\r\n789012\r\n0\r\n\r\n"
          )

        :gen_tcp.close(sock2)
      end)

    url = "http://127.0.0.1:#{port}/stream"

    assert {:ok, %{status: 200, body: "helloworld"}} =
             BoundedGet.get(url, max_body_bytes: 10, timeout_ms: 2_000)

    assert {:error, :body_too_large} =
             BoundedGet.get(url, max_body_bytes: 10, timeout_ms: 2_000)

    Task.await(server, 5_000)
  end
end
