defmodule World.WtTicketTest do
  use ExUnit.Case, async: false

  alias World.WtTicket

  @session_pub :crypto.strong_rand_bytes(32)

  test "generate embeds §6.1 claims; aud equals wt_endpoint; renewable_until > exp" do
    endpoint = Application.fetch_env!(:world, :wt_endpoint)

    assert {:ok, token, jti, ^endpoint, ttl} =
             WtTicket.generate("local", "anon-sub", "wire-a", @session_pub)

    assert ttl == Application.fetch_env!(:world, :wt_ticket_ttl_seconds)
    assert {:ok, claims} = WtTicket.verify(token)

    assert claims["aud"] == WtTicket.normalize_endpoint(endpoint)
    assert claims["aud"] == endpoint |> WtTicket.normalize_endpoint()
    assert claims["sub"] == "anon-sub"
    assert claims["room_id"] == "local"
    assert claims["wire_cap"] == "wire-a"
    assert claims["role"] == "guest"
    assert claims["jti"] == jti
    assert claims["iss"] == "alchemy-world"
    assert is_integer(claims["exp"])
    assert is_integer(claims["renewable_until"])
    assert claims["renewable_until"] > claims["exp"]
    assert claims["spk_hash"] == WtTicket.spk_hash(@session_pub)
    refute claims["aud"] == "alchemy-wt-gateway"
  end

  test "normalize_endpoint strips exactly one trailing slash" do
    assert WtTicket.normalize_endpoint(" https://gateway.example/wt/ ") ==
             "https://gateway.example/wt"

    assert WtTicket.normalize_endpoint("https://gateway.example/wt//") ==
             "https://gateway.example/wt/"

    assert WtTicket.normalize_endpoint("/") == "/"
  end

  test "rejects empty wire_cap and invalid room_id (fail-closed)" do
    assert {:error, :invalid_wt_ticket_args} =
             WtTicket.generate("local", "anon", "", @session_pub)

    assert {:error, :invalid_wt_ticket_args} =
             WtTicket.generate("bad/room", "anon", "wire-a", @session_pub)
  end

  test "rejects unconfigured wt_endpoint" do
    previous = Application.fetch_env!(:world, :wt_endpoint)

    try do
      Application.put_env(:world, :wt_endpoint, "  ")

      assert {:error, :wt_endpoint_unconfigured} =
               WtTicket.generate("local", "anon", "wire-a", @session_pub)
    after
      Application.put_env(:world, :wt_endpoint, previous)
    end
  end

  test "rejects forbidden fixed aud string as endpoint" do
    previous = Application.fetch_env!(:world, :wt_endpoint)

    try do
      Application.put_env(:world, :wt_endpoint, "alchemy-wt-gateway")

      assert {:error, :wt_endpoint_forbidden_aud} =
               WtTicket.generate("local", "anon", "wire-a", @session_pub)
    after
      Application.put_env(:world, :wt_endpoint, previous)
    end
  end

  test "spk_hash of 32 zero bytes matches protocol vector" do
    assert WtTicket.spk_hash(<<0::size(256)>>) ==
             "66687aadf862bd776c8fc18b8e9f8e20089714856ee233b3902a591d0d5f2925"
  end
end
