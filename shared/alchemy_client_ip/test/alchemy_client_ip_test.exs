defmodule AlchemyClientIpTest do
  use ExUnit.Case, async: true

  import Plug.Conn
  import Plug.Test

  @otp_app :alchemy_client_ip

  setup do
    previous = Application.get_env(@otp_app, :trusted_proxies, [])

    on_exit(fn ->
      Application.put_env(@otp_app, :trusted_proxies, previous)
    end)

    :ok
  end

  test "without trusted proxies uses peer IP" do
    Application.put_env(@otp_app, :trusted_proxies, [])
    conn = conn(:get, "/") |> Map.put(:remote_ip, {203, 0, 113, 10})
    assert AlchemyClientIp.from_conn(conn, otp_app: @otp_app) == "203.0.113.10"
  end

  test "trusted proxy prefers CF-Connecting-IP" do
    Application.put_env(@otp_app, :trusted_proxies, ["127.0.0.1"])

    conn =
      conn(:get, "/")
      |> Map.put(:remote_ip, {127, 0, 0, 1})
      |> put_req_header("cf-connecting-ip", "198.51.100.7")
      |> put_req_header("x-forwarded-for", "203.0.113.99")

    assert AlchemyClientIp.from_conn(conn, otp_app: @otp_app) == "198.51.100.7"
  end

  test "trusted proxy falls back to X-Forwarded-For" do
    Application.put_env(@otp_app, :trusted_proxies, ["127.0.0.1"])

    conn =
      conn(:get, "/")
      |> Map.put(:remote_ip, {127, 0, 0, 1})
      |> put_req_header("x-forwarded-for", "203.0.113.50")

    assert AlchemyClientIp.from_conn(conn, otp_app: @otp_app) == "203.0.113.50"
  end

  test "untrusted peer ignores CF-Connecting-IP" do
    Application.put_env(@otp_app, :trusted_proxies, ["127.0.0.1"])

    conn =
      conn(:get, "/")
      |> Map.put(:remote_ip, {203, 0, 113, 10})
      |> put_req_header("cf-connecting-ip", "198.51.100.7")
      |> put_req_header("x-forwarded-for", "198.51.100.7")

    assert AlchemyClientIp.from_conn(conn, otp_app: @otp_app) == "203.0.113.10"
  end

  test "trusted proxy with invalid CF-Connecting-IP falls back to X-Forwarded-For" do
    Application.put_env(@otp_app, :trusted_proxies, ["127.0.0.1"])

    conn =
      conn(:get, "/")
      |> Map.put(:remote_ip, {127, 0, 0, 1})
      |> put_req_header("cf-connecting-ip", "not-an-ip")
      |> put_req_header("x-forwarded-for", "203.0.113.50")

    assert AlchemyClientIp.from_conn(conn, otp_app: @otp_app) == "203.0.113.50"
  end

  describe "trusted_proxy_peer?/2" do
    defp peer_conn(ip), do: conn(:get, "/") |> Map.put(:remote_ip, ip)

    test "false when no proxies are configured" do
      Application.put_env(@otp_app, :trusted_proxies, [])
      refute AlchemyClientIp.trusted_proxy_peer?(peer_conn({127, 0, 0, 1}), otp_app: @otp_app)
    end

    test "true for an exact configured proxy, false for any other peer" do
      Application.put_env(@otp_app, :trusted_proxies, ["127.0.0.1"])
      assert AlchemyClientIp.trusted_proxy_peer?(peer_conn({127, 0, 0, 1}), otp_app: @otp_app)
      refute AlchemyClientIp.trusted_proxy_peer?(peer_conn({203, 0, 113, 10}), otp_app: @otp_app)
    end

    test "matches CIDR blocks" do
      Application.put_env(@otp_app, :trusted_proxies, ["10.1.0.0/16"])
      assert AlchemyClientIp.trusted_proxy_peer?(peer_conn({10, 1, 2, 3}), otp_app: @otp_app)
      refute AlchemyClientIp.trusted_proxy_peer?(peer_conn({10, 2, 0, 1}), otp_app: @otp_app)
    end

    test "agrees with from_conn: a trusted peer's headers are honoured, others' are not" do
      Application.put_env(@otp_app, :trusted_proxies, ["127.0.0.1"])

      trusted = peer_conn({127, 0, 0, 1}) |> put_req_header("cf-connecting-ip", "198.51.100.7")
      other = peer_conn({203, 0, 113, 10}) |> put_req_header("cf-connecting-ip", "198.51.100.7")

      assert AlchemyClientIp.trusted_proxy_peer?(trusted, otp_app: @otp_app)
      assert AlchemyClientIp.from_conn(trusted, otp_app: @otp_app) == "198.51.100.7"
      refute AlchemyClientIp.trusted_proxy_peer?(other, otp_app: @otp_app)
      assert AlchemyClientIp.from_conn(other, otp_app: @otp_app) == "203.0.113.10"
    end
  end
end
