defmodule World.Relay.HealthMonitorTest do
  use ExUnit.Case, async: false

  alias World.Relay
  alias World.Relay.HealthMonitor
  alias World.Relay.HealthProbe

  @nodes [
    %{
      relay_id: "relay-a",
      allocate_url: "http://127.0.0.1:7450/v1/allocate",
      connect_url: "tls/127.0.0.1:7447",
      enabled: true,
      weight: 200
    },
    %{
      relay_id: "relay-b",
      allocate_url: "http://127.0.0.1:7451/v1/allocate",
      connect_url: "tls/127.0.0.1:7448",
      enabled: true,
      weight: 100
    }
  ]

  setup do
    prev_relays = Application.get_env(:world, :relays)
    assert :ok = Relay.reload(@nodes)

    on_exit(fn ->
      if is_nil(prev_relays) do
        Application.delete_env(:world, :relays)
      else
        Application.put_env(:world, :relays, prev_relays)
      end

      :ok = Relay.reload(:env)
    end)

    :ok
  end

  test "probes /health, records latency, evicts down relay with backoff, and restores on recovery" do
    # 1. Both healthy -> relay-a wins (higher weight).
    http_ok = fn url, _opts ->
      latency = if String.contains?(url, "7450"), do: 15, else: 20
      {:ok, %{status: 200, body: ~s({"ok":true}), latency_ms: latency}}
    end

    assert :ok = Relay.check_all_now(http_fun: http_ok, now_ms: 1_000)
    assert {:ok, %{relay_id: "relay-a"}} = Relay.select_relay(1_000)

    assert {:ok, {_node, %{status: :healthy, latency_ms: 15, failures: 0}}} =
             Relay.get_status("relay-a")

    # 2. relay-a goes down -> automatically fails over to relay-b and sets backoff.
    http_a_down = fn url, _opts ->
      if String.contains?(url, "7450") do
        {:error, :econnrefused}
      else
        {:ok, %{status: 200, body: ~s({"ok":true}), latency_ms: 20}}
      end
    end

    assert :ok = Relay.check_all_now(http_fun: http_a_down, now_ms: 2_000)
    assert {:ok, %{relay_id: "relay-b"}} = Relay.select_relay(2_000)

    assert {:ok, {_node, %{status: :unhealthy, failures: 1, next_check_ms: next_ms}}} =
             Relay.get_status("relay-a")

    assert next_ms > 2_000

    # Non-forced probe before backoff expires skips relay-a.
    assert :ok = Relay.check_all_now(http_fun: http_ok, now_ms: 2_500, force: false)
    assert {:ok, {_node, %{status: :unhealthy, failures: 1}}} = Relay.get_status("relay-a")

    # Once backoff expires, relay-a recovers to :healthy and wins selection again.
    assert :ok = Relay.check_all_now(http_fun: http_ok, now_ms: next_ms + 1, force: false)
    assert {:ok, {_node, %{status: :healthy, failures: 0}}} = Relay.get_status("relay-a")
    assert {:ok, %{relay_id: "relay-a"}} = Relay.select_relay(next_ms + 1)
  end

  test "evicts relay on 429 overload with Retry-After and fails closed when all relays unavailable" do
    http_a_429 = fn url, _opts ->
      if String.contains?(url, "7450") do
        {:ok,
         %{
           status: 429,
           body: ~s({"ok":false,"overloaded":true}),
           headers: %{"retry-after" => ["12"]}
         }}
      else
        {:ok, %{status: 200, body: ~s({"ok":true}), latency_ms: 10}}
      end
    end

    assert :ok = Relay.check_all_now(http_fun: http_a_429, now_ms: 5_000)
    assert {:ok, %{relay_id: "relay-b"}} = Relay.select_relay(5_000)

    assert {:ok, {_node, %{status: :overloaded, cooldown_until_ms: 17_000}}} =
             Relay.get_status("relay-a")

    # Now relay-b also returns 503 -> all relays unavailable (fail-closed).
    http_all_bad = fn _url, _opts -> {:ok, %{status: 503, body: ~s({"ok":false})}} end
    assert :ok = Relay.check_all_now(http_fun: http_all_bad, now_ms: 6_000)
    assert {:error, :relay_unavailable} = Relay.select_relay(6_000)
  end

  test "report_overloaded immediately evicts relay from selection" do
    assert {:ok, %{relay_id: "relay-a"}} = Relay.select_relay()
    assert :ok = Relay.report_overloaded("relay-a", 10)
    assert {:ok, %{relay_id: "relay-b"}} = Relay.select_relay()
    assert {:error, :unknown_relay} = Relay.report_overloaded("nonexistent", 5)
  end

  test "compute_backoff_ms grows exponentially and caps at 60_000ms" do
    assert HealthMonitor.compute_backoff_ms(5_000, 1) == 5_000
    assert HealthMonitor.compute_backoff_ms(5_000, 2) == 10_000
    assert HealthMonitor.compute_backoff_ms(5_000, 3) == 20_000
    assert HealthMonitor.compute_backoff_ms(5_000, 4) == 40_000
    assert HealthMonitor.compute_backoff_ms(5_000, 5) == 60_000
    assert HealthMonitor.compute_backoff_ms(5_000, 10) == 60_000
  end

  test "report_unhealthy evicts relay and does not alter disabled nodes" do
    nodes_with_disabled =
      @nodes ++
        [
          %{
            relay_id: "relay-off",
            allocate_url: "http://127.0.0.1:7452/v1/allocate",
            connect_url: "tls/127.0.0.1:7449",
            enabled: false,
            weight: 100
          }
        ]

    assert :ok = Relay.reload(nodes_with_disabled)
    assert :ok = Relay.report_unhealthy("relay-a", :connect_failed)
    assert {:ok, %{relay_id: "relay-b"}} = Relay.select_relay()
    assert {:ok, {_node, %{status: :unhealthy, failures: 1}}} = Relay.get_status("relay-a")

    assert :ok = Relay.report_overloaded("relay-off", 10)
    assert :ok = Relay.report_unhealthy("relay-off", :down)
    assert {:ok, {_node, %{status: :disabled}}} = Relay.get_status("relay-off")
  end

  test "parse_health_body fails closed on non-ok JSON and classifies overload markers" do
    assert HealthProbe.parse_health_body(~s({"ok":true})) == :healthy
    assert HealthProbe.parse_health_body(~s({"overloaded":true})) == :overloaded
    assert HealthProbe.parse_health_body(~s({"ok":true,"overloaded":true})) == :overloaded
    assert HealthProbe.parse_health_body(~s({"capacity_exceeded":true})) == :overloaded
    assert HealthProbe.parse_health_body(~s({})) == :unhealthy
    assert HealthProbe.parse_health_body(~s({"error":"down"})) == :unhealthy
    assert HealthProbe.parse_health_body(~s({"ok":false})) == :unhealthy
    assert HealthProbe.parse_health_body(~s({"ok":"true"})) == :unhealthy
    assert HealthProbe.parse_health_body(~s({"ok":null})) == :unhealthy
    assert HealthProbe.parse_health_body("not-json") == :unhealthy
  end

  test "rejects 3xx redirects fail-closed during health probe" do
    http_redirect = fn url, _opts ->
      if String.contains?(url, "7450") do
        {:ok, %{status: 302, body: "", headers: %{"location" => ["http://evil.example/health"]}}}
      else
        {:ok, %{status: 200, body: ~s({"ok":true}), latency_ms: 5}}
      end
    end

    assert :ok = Relay.check_all_now(http_fun: http_redirect, now_ms: 10_000)

    assert {:ok, {_node, %{status: :unhealthy, last_error: :redirect_rejected}}} =
             Relay.get_status("relay-a")

    assert {:ok, %{relay_id: "relay-b"}} = Relay.select_relay(10_000)
  end

  test "default_http_get handles 200, 429+Retry-After, 3xx no-redirect, and 4 KiB body cap over loopback" do
    # 200 OK
    url_200 =
      serve_once_http(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}"
      )

    assert {:ok, %{status: 200, body: "{\"ok\":true}"}} =
             HealthProbe.default_http_get(url_200, timeout_ms: 1_000)

    # 429 with Retry-After
    url_429 =
      serve_once_http(
        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 9\r\nContent-Length: 2\r\n\r\n{}"
      )

    assert {:ok, %{status: 429, headers: headers}} =
             HealthProbe.default_http_get(url_429, timeout_ms: 1_000)

    assert headers["retry-after"] == ["9"]

    # 302 redirect is NOT followed
    url_302 =
      serve_once_http(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/other\r\nContent-Length: 0\r\n\r\n"
      )

    assert {:ok, %{status: 302}} = HealthProbe.default_http_get(url_302, timeout_ms: 1_000)

    # Oversize body (> 4 KiB) rejected fail-closed
    big_body = String.duplicate("a", 5_000)

    url_big =
      serve_once_http(
        "HTTP/1.1 200 OK\r\nContent-Length: #{byte_size(big_body)}\r\n\r\n" <> big_body
      )

    assert {:error, :body_too_large} =
             HealthProbe.default_http_get(url_big, timeout_ms: 1_000, max_body_bytes: 4_096)
  end

  test "probe exception does not crash HealthMonitor and isolates failing node" do
    pid = Process.whereis(HealthMonitor)
    assert is_pid(pid)

    assert :ok =
             Relay.check_all_now(
               now_ms: 50_000,
               http_fun: fn
                 "http://127.0.0.1:7450/health", _opts ->
                   raise "simulated transport crash"

                 "http://127.0.0.1:7451/health", _opts ->
                   {:ok, %{status: 200, headers: %{}, body: ~s({"ok":true})}}
               end
             )

    # GenServer survived without restart
    assert Process.whereis(HealthMonitor) == pid

    assert {:ok,
            {_node_a,
             %{status: :unhealthy, last_error: {:probe_exception, "simulated transport crash"}}}} =
             Relay.get_status("relay-a")

    assert {:ok, {_node_b, %{status: :healthy}}} = Relay.get_status("relay-b")
  end

  defp serve_once_http(raw_response) do
    {:ok, listen} =
      :gen_tcp.listen(0, [:binary, active: false, reuseaddr: true, ip: {127, 0, 0, 1}])

    {:ok, port} = :inet.port(listen)

    spawn(fn ->
      case :gen_tcp.accept(listen, 2_000) do
        {:ok, sock} ->
          _ = :gen_tcp.recv(sock, 0, 1_000)
          :ok = :gen_tcp.send(sock, raw_response)
          :gen_tcp.close(sock)

        _ ->
          :ok
      end

      :gen_tcp.close(listen)
    end)

    "http://127.0.0.1:#{port}/health"
  end
end
