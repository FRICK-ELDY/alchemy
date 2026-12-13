defmodule World.GatewayNotifyTest do
  use ExUnit.Case, async: false

  alias World.GatewayNotify

  defmodule GatewayStubPlug do
    @moduledoc false
    import Plug.Conn

    def init(opts), do: opts

    def call(conn, opts) do
      parent = Keyword.fetch!(opts, :parent)
      {:ok, body, conn} = read_body(conn)

      send(
        parent,
        {:revoke_http, conn.method, conn.request_path,
         get_req_header(conn, "x-alchemy-internal-token"), body}
      )

      conn
      |> put_resp_content_type("application/json")
      |> send_resp(200, ~s({"ok":true}))
    end
  end

  setup do
    previous_mode = Application.get_env(:world, :gateway_notify_mode)
    previous_stub = Application.get_env(:world, :gateway_notify_stub)
    previous_url = Application.get_env(:world, :wt_gateway_internal_url)
    previous_token = Application.get_env(:world, :wt_gateway_internal_token)

    on_exit(fn ->
      restore(:gateway_notify_mode, previous_mode)
      restore(:gateway_notify_stub, previous_stub)
      restore(:wt_gateway_internal_url, previous_url)
      restore(:wt_gateway_internal_token, previous_token)
    end)

    :ok
  end

  test "stub mode delivers revoke payload to pid" do
    Application.put_env(:world, :gateway_notify_mode, :stub)
    Application.put_env(:world, :gateway_notify_stub, self())

    assert :ok = GatewayNotify.revoke("room-a", "sub-b", "kick")
    assert_receive {:gateway_revoke, "room-a", "sub-b", "kick"}
  end

  test "stub mode calls arity-1 function" do
    parent = self()
    Application.put_env(:world, :gateway_notify_mode, :stub)

    Application.put_env(:world, :gateway_notify_stub, fn payload ->
      send(parent, {:fn_revoke, payload})
    end)

    assert :ok = GatewayNotify.revoke("r1", "s1", "denied")
    assert_receive {:fn_revoke, %{room_id: "r1", sub: "s1", reason: "denied"}}
  end

  test "http_deliver posts JSON to /internal/v1/wt/revoke" do
    {:ok, listen} =
      :gen_tcp.listen(0, [:binary, active: false, reuseaddr: true, ip: {127, 0, 0, 1}])

    {:ok, port} = :inet.port(listen)
    :ok = :gen_tcp.close(listen)

    {:ok, pid} =
      Bandit.start_link(
        plug: {GatewayStubPlug, [parent: self()]},
        scheme: :http,
        port: port,
        ip: {127, 0, 0, 1},
        thousand_island_options: [num_acceptors: 1]
      )

    on_exit(fn -> Process.exit(pid, :normal) end)

    Application.put_env(:world, :gateway_notify_mode, :http)
    Application.put_env(:world, :wt_gateway_internal_url, "http://127.0.0.1:#{port}")
    Application.put_env(:world, :wt_gateway_internal_token, "test-gw-token")

    assert :ok =
             GatewayNotify.http_deliver(%{room_id: "demo", sub: "guest", reason: "kick"})

    assert_receive {:revoke_http, "POST", "/internal/v1/wt/revoke", ["test-gw-token"], body}
    assert Jason.decode!(body) == %{"room_id" => "demo", "sub" => "guest", "reason" => "kick"}
  end

  test "http mode logs and returns :ok when Gateway is down" do
    Application.put_env(:world, :gateway_notify_mode, :http)
    Application.put_env(:world, :wt_gateway_internal_url, "http://127.0.0.1:9")
    Application.put_env(:world, :wt_gateway_internal_token, "tok")

    assert :ok = GatewayNotify.revoke("room", "sub", "kick")
  end

  defp restore(key, nil), do: Application.delete_env(:world, key)
  defp restore(key, value), do: Application.put_env(:world, key, value)
end
