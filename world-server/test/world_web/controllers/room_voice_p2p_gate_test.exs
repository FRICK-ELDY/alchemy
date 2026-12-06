defmodule WorldWeb.RoomVoiceP2pGateTest do
  @moduledoc """
  x014b: `POST /api/v1/rooms/:room_id/tokens` stamps `allow_p2p: false` for every caller, and the
  voice gate adds **no** S2S (`AuthAccess`) call on top of the existing visibility ACL.

  Scope of the S2S assertion: it counts `World.AuthAccess.allowed?/3` lookups (observed via
  the `:auth_access_stub` test hook). Structurally, `World.VoiceRouting.allow_p2p/1` is a pure
  function (see `World.VoiceRoutingTest`); a new S2S path under a different module would need
  its own assertion.
  """
  use WorldWeb.ConnCase, async: false

  alias World.Rooms
  alias World.TestAuthHelpers

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @adult "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @minor "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    previous = Application.get_env(:world, :auth_access_stub)
    on_exit(fn -> Application.put_env(:world, :auth_access_stub, previous) end)
    %{signer: signer}
  end

  defp as(conn, signer, sub, age_tier),
    do: TestAuthHelpers.put_auth(conn, signer, sub, age_tier: age_tier)

  defp token_params(role) do
    %{
      role: role,
      session_pub: Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
    }
  end

  defp issue(signer, room_id, sub, age_tier, role) do
    build_conn()
    |> as(signer, sub, age_tier)
    |> post("/api/v1/rooms/#{room_id}/tokens", token_params(role))
    |> json_response(200)
  end

  defp create_room!(signer, room_id, visibility) do
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", %{room_id: room_id, visibility: visibility})
    |> json_response(201)

    issue(signer, room_id, @owner, "adult", "host")
    assert {:ok, %{state: "active"}} = Rooms.activate_as_host(room_id, @owner)
  end

  test "every caller gets allow_p2p: false (minor / adult, guest / host)", %{signer: signer} do
    create_room!(signer, "voice-gate-pub", "public")

    for {sub, tier, role} <- [
          {@minor, "minor", "guest"},
          {@adult, "adult", "guest"},
          {@owner, "adult", "host"},
          {@owner, "minor", "guest"}
        ] do
      assert %{"allow_p2p" => false} = issue(signer, "voice-gate-pub", sub, tier, role)
    end
  end

  test "a missing age_tier claim is still allow_p2p: false", %{signer: signer} do
    create_room!(signer, "voice-gate-noclaim", "public")

    assert %{"allow_p2p" => false} =
             build_conn()
             |> as(signer, @adult, nil)
             |> post("/api/v1/rooms/voice-gate-noclaim/tokens", token_params("guest"))
             |> json_response(200)
  end

  test "the voice gate adds no S2S call on /tokens", %{signer: signer} do
    calls = :counters.new(1, [])

    Application.put_env(:world, :auth_access_stub, fn _owner, _viewer, _visibility ->
      :counters.add(calls, 1, 1)
      true
    end)

    # Public: visibility ACL needs no lookup, so the whole /tokens path makes zero S2S calls.
    create_room!(signer, "voice-gate-s2s-pub", "public")
    before_pub = :counters.get(calls, 1)

    assert %{"allow_p2p" => false} =
             issue(signer, "voice-gate-s2s-pub", @adult, "adult", "guest")

    assert :counters.get(calls, 1) == before_pub

    # Friends: exactly the one pre-existing visibility lookup, nothing for voice routing.
    create_room!(signer, "voice-gate-s2s-friends", "friends")
    before_friends = :counters.get(calls, 1)

    assert %{"allow_p2p" => false} =
             issue(signer, "voice-gate-s2s-friends", @adult, "adult", "guest")

    assert :counters.get(calls, 1) - before_friends == 1
  end
end
