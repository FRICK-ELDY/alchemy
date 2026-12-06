defmodule WorldWeb.RoomContentRatingTest do
  @moduledoc """
  x0146: minor × adult_social / nsfw Hard AccessGate (catalog / show / Token+Allocation /
  takeover / create) over the real HTTP stack.
  """
  use WorldWeb.ConnCase, async: false

  alias World.Rooms
  alias World.Rooms.Catalog
  alias World.TestAuthHelpers

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @adult "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"
  @minor "c3c3c3c3-c3c3-c3c3-c3c3-c3c3c3c3c3c3"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    %{signer: signer}
  end

  defp as(conn, signer, sub, age_tier),
    do: TestAuthHelpers.put_auth(conn, signer, sub, age_tier: age_tier)

  defp token_params(extra) do
    Map.put_new(
      extra,
      :session_pub,
      Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
    )
  end

  defp create_room!(signer, room_id, rating) do
    params = %{room_id: room_id, visibility: "public"}
    params = if rating, do: Map.put(params, :content_rating, rating), else: params

    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms", params)
    |> json_response(201)
  end

  # Public catalog lists live sessions only (x0080 / #308): issue host Token then activate.
  defp activate!(signer, room_id) do
    build_conn()
    |> as(signer, @owner, "adult")
    |> post("/api/v1/rooms/#{room_id}/tokens", token_params(%{role: "host"}))
    |> json_response(200)

    assert {:ok, %{state: "active"}} = Rooms.activate_as_host(room_id, @owner)
  end

  defp catalog_ids(signer, sub, age_tier, query \\ "") do
    %{"rooms" => rooms} =
      build_conn()
      |> as(signer, sub, age_tier)
      |> get("/api/v1/rooms" <> query)
      |> json_response(200)

    rooms |> Enum.map(& &1["room_id"]) |> Enum.sort()
  end

  defp seed_three!(signer, prefix) do
    ids = %{
      all: "#{prefix}-all",
      social: "#{prefix}-social",
      nsfw: "#{prefix}-nsfw"
    }

    create_room!(signer, ids.all, nil)
    create_room!(signer, ids.social, "adult_social")
    create_room!(signer, ids.nsfw, "nsfw")
    Enum.each(Map.values(ids), &activate!(signer, &1))
    ids
  end

  test "create defaults to all_ages and echoes content_rating", %{signer: signer} do
    assert %{"content_rating" => "all_ages"} = create_room!(signer, "rate-default", nil)
    assert %{"content_rating" => "nsfw"} = create_room!(signer, "rate-nsfw", "nsfw")

    assert {:ok, %{content_rating: "all_ages"}} = Rooms.get("rate-default")
    assert {:ok, %{content_rating: "nsfw"}} = Rooms.get("rate-nsfw")
  end

  test "create treats JSON null content_rating as the all_ages default", %{signer: signer} do
    assert %{"content_rating" => "all_ages"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{room_id: "rate-null", content_rating: nil})
             |> json_response(201)
  end

  test "create rejects an unknown content_rating (422)", %{signer: signer} do
    assert %{"error" => "invalid_content_rating"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{room_id: "rate-bad", content_rating: "r18"})
             |> json_response(422)
  end

  test "minor cannot create adult-rated rooms but can create all_ages", %{signer: signer} do
    for rating <- ["adult_social", "nsfw"] do
      assert %{"error" => "content_rating_forbidden"} =
               build_conn()
               |> as(signer, @minor, "minor")
               |> post("/api/v1/rooms", %{room_id: "minor-#{rating}", content_rating: rating})
               |> json_response(403)

      assert {:error, :not_found} = Rooms.get("minor-#{rating}")
    end

    assert %{"content_rating" => "all_ages"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> post("/api/v1/rooms", %{room_id: "minor-ok"})
             |> json_response(201)
  end

  test "minor catalog hides adult_social / nsfw; adult sees all (server-side)", %{signer: signer} do
    ids = seed_three!(signer, "cat")

    assert [ids.all] == catalog_ids(signer, @minor, "minor")
    assert Enum.sort([ids.all, ids.social, ids.nsfw]) == catalog_ids(signer, @adult, "adult")

    %{"rooms" => rooms} =
      build_conn()
      |> as(signer, @adult, "adult")
      |> get("/api/v1/rooms")
      |> json_response(200)

    assert %{"content_rating" => "nsfw"} = Enum.find(rooms, &(&1["room_id"] == ids.nsfw))
  end

  test "claim missing age_tier is treated as minor (fail-closed)", %{signer: signer} do
    ids = seed_three!(signer, "nomiss")

    assert [ids.all] == catalog_ids(signer, @adult, nil)

    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @adult, nil)
             |> post("/api/v1/rooms/#{ids.nsfw}/tokens", token_params(%{role: "guest"}))
             |> json_response(403)
  end

  test "minor mine=1 omits own adult-rated rooms (legacy owner)", %{signer: signer} do
    assert {:ok, _, _, _} = Rooms.create("legacy-nsfw", @minor, "public", "nsfw")
    assert {:ok, _, _, _} = Rooms.create("legacy-all", @minor, "public", "all_ages")

    assert ["legacy-all"] == catalog_ids(signer, @minor, "minor", "?mine=1")
    assert ["legacy-all", "legacy-nsfw"] == catalog_ids(signer, @minor, "adult", "?mine=1")
  end

  test "minor Token / Allocation request on adult room is 403; adult succeeds", %{signer: signer} do
    ids = seed_three!(signer, "tok")

    for id <- [ids.social, ids.nsfw], role <- ["guest", "host"] do
      assert %{"error" => "content_rating_forbidden"} =
               build_conn()
               |> as(signer, @minor, "minor")
               |> post("/api/v1/rooms/#{id}/tokens", token_params(%{role: role}))
               |> json_response(403)
    end

    # Owner is not exempt from the gate once their tier is minor.
    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @owner, "minor")
             |> post("/api/v1/rooms/#{ids.nsfw}/tokens", token_params(%{role: "host"}))
             |> json_response(403)

    assert %{"token" => _, "allocation_token" => _, "content_rating" => "all_ages"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> post("/api/v1/rooms/#{ids.all}/tokens", token_params(%{role: "guest"}))
             |> json_response(200)

    for {id, rating} <- [{ids.social, "adult_social"}, {ids.nsfw, "nsfw"}] do
      assert %{"token" => _, "allocation_token" => _, "content_rating" => ^rating} =
               build_conn()
               |> as(signer, @adult, "adult")
               |> post("/api/v1/rooms/#{id}/tokens", token_params(%{role: "guest"}))
               |> json_response(200)
    end
  end

  test "minor show / takeover on adult room is 403", %{signer: signer} do
    ids = seed_three!(signer, "show")

    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> get("/api/v1/rooms/#{ids.nsfw}")
             |> json_response(403)

    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> post("/api/v1/rooms/#{ids.social}/takeover", %{})
             |> json_response(403)

    assert %{"room_id" => id, "content_rating" => "nsfw"} =
             build_conn()
             |> as(signer, @adult, "adult")
             |> get("/api/v1/rooms/#{ids.nsfw}")
             |> json_response(200)

    assert id == ids.nsfw

    assert %{"content_rating" => "all_ages"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> get("/api/v1/rooms/#{ids.all}")
             |> json_response(200)
  end

  test "minor-tier host cannot handover an adult room (live host untouched)", %{signer: signer} do
    ids = seed_three!(signer, "ho")

    # Without the gate this would be `handover(nil)` → dormant. @owner is the live host.
    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @owner, "minor")
             |> post("/api/v1/rooms/#{ids.nsfw}/handover", %{})
             |> json_response(403)

    assert {:ok, %{state: "active", active_host_sub: @owner}} = Rooms.get_session(ids.nsfw)
  end

  test "minor-tier candidate cannot accept handover of an adult room (CAS not run)", %{
    signer: signer
  } do
    ids = seed_three!(signer, "acc")

    assert %{"eligible_host_subs" => [@adult]} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> put("/api/v1/rooms/#{ids.nsfw}/eligible_hosts", %{subs: [@adult]})
             |> json_response(200)

    assert %{"handover_candidate_sub" => @adult} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms/#{ids.nsfw}/handover", %{target_sub: @adult})
             |> json_response(200)

    # Legit candidate, but their JWT says minor: without the gate this would displace @owner.
    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @adult, "minor")
             |> post("/api/v1/rooms/#{ids.nsfw}/handover/accept", %{})
             |> json_response(403)

    assert {:ok, %{state: "active", active_host_sub: @owner, handover_candidate_sub: @adult}} =
             Rooms.get_session(ids.nsfw)

    # Same candidate with an adult tier is accepted (gate is tier-driven, not user-driven).
    assert %{"active_host_sub" => @adult} =
             build_conn()
             |> as(signer, @adult, "adult")
             |> post("/api/v1/rooms/#{ids.nsfw}/handover/accept", %{})
             |> json_response(200)
  end

  test "minor-tier owner cannot takeover their dormant adult room", %{signer: signer} do
    create_room!(signer, "dormant-nsfw", "nsfw")

    # Without the gate the owner's takeover of a dormant room would claim host.
    assert %{"error" => "content_rating_forbidden"} =
             build_conn()
             |> as(signer, @owner, "minor")
             |> post("/api/v1/rooms/dormant-nsfw/takeover", %{})
             |> json_response(403)

    assert {:ok, %{state: "dormant", active_host_sub: nil}} = Rooms.get_session("dormant-nsfw")
  end

  test "visibility ACL runs before the rating gate (no rating leak on invisible rooms)", %{
    signer: signer
  } do
    assert %{"room_id" => "hidden-adult"} =
             build_conn()
             |> as(signer, @owner, "adult")
             |> post("/api/v1/rooms", %{
               room_id: "hidden-adult",
               visibility: "private",
               content_rating: "nsfw"
             })
             |> json_response(201)

    assert %{"error" => "visibility_forbidden"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> post("/api/v1/rooms/hidden-adult/tokens", token_params(%{role: "guest"}))
             |> json_response(403)

    assert %{"error" => "visibility_forbidden"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> get("/api/v1/rooms/hidden-adult")
             |> json_response(403)
  end

  test "default-rated room is enterable by minors", %{signer: signer} do
    create_room!(signer, "plain", nil)

    assert %{"token" => _, "content_rating" => "all_ages"} =
             build_conn()
             |> as(signer, @minor, "minor")
             |> post("/api/v1/rooms/plain/tokens", token_params(%{role: "guest"}))
             |> json_response(200)
  end

  test "Rooms.create/4 rejects an invalid rating at the domain layer" do
    assert {:error, :invalid_content_rating} = Rooms.create("dom-bad", @owner, "public", "r18")
    assert {:error, :invalid_content_rating} = Rooms.create("dom-bad", @owner, "public", nil)
    assert {:error, :not_found} = Rooms.get("dom-bad")
  end

  describe "anonymous callers (WORLD_ALLOW_ANON_TOKENS) are treated as minor" do
    setup do
      prev = Application.get_env(:world, :allow_anon_tokens)
      Application.put_env(:world, :allow_anon_tokens, true)

      on_exit(fn ->
        if is_nil(prev),
          do: Application.delete_env(:world, :allow_anon_tokens),
          else: Application.put_env(:world, :allow_anon_tokens, prev)
      end)
    end

    test "no JWT: adult rating create / token / catalog are blocked", %{signer: signer} do
      ids = seed_three!(signer, "anon")

      assert %{"error" => "content_rating_forbidden"} =
               build_conn()
               |> post("/api/v1/rooms", %{
                 sub: "anon",
                 room_id: "anon-nsfw",
                 content_rating: "nsfw"
               })
               |> json_response(403)

      assert %{"error" => "content_rating_forbidden"} =
               build_conn()
               |> post(
                 "/api/v1/rooms/#{ids.nsfw}/tokens",
                 token_params(%{sub: "anon", role: "guest"})
               )
               |> json_response(403)

      assert %{"rooms" => rooms} =
               build_conn() |> get("/api/v1/rooms", %{sub: "anon"}) |> json_response(200)

      assert [ids.all] == rooms |> Enum.map(& &1["room_id"]) |> Enum.sort()
    end
  end

  describe "x0147 promote + key rotate" do
    defp promote(conn, signer, sub, age_tier, room_id, rating) do
      conn
      |> as(signer, sub, age_tier)
      |> put("/api/v1/rooms/#{room_id}/content_rating", %{content_rating: rating})
    end

    defp issue_token(signer, sub, age_tier, room_id, role) do
      build_conn()
      |> as(signer, sub, age_tier)
      |> post("/api/v1/rooms/#{room_id}/tokens", token_params(%{role: role}))
    end

    test "promote bumps epoch + key; minor re-token is 403, adult re-token gets the new epoch",
         %{signer: signer} do
      create_room!(signer, "pro-room", nil)

      assert %{"room_key_epoch" => 0, "room_key" => old_key} =
               signer |> issue_token(@owner, "adult", "pro-room", "host") |> json_response(200)

      # Minor holds a pre-promotion all_ages Token.
      assert %{"room_key_epoch" => 0} =
               signer |> issue_token(@minor, "minor", "pro-room", "guest") |> json_response(200)

      assert %{"content_rating" => "nsfw", "room_key_epoch" => 1} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-room", "nsfw")
               |> json_response(200)

      assert {:ok, %{content_rating: "nsfw", room_key_epoch: 1, denied_subs: "[]"}} =
               Rooms.get("pro-room")

      assert %{"error" => "content_rating_forbidden"} =
               signer |> issue_token(@minor, "minor", "pro-room", "guest") |> json_response(403)

      assert %{"room_key_epoch" => 1, "room_key" => new_key, "content_rating" => "nsfw"} =
               signer |> issue_token(@adult, "adult", "pro-room", "guest") |> json_response(200)

      assert new_key != old_key
    end

    test "a pre-promotion Token sees the new epoch via the probe; host re-Token parks the old key",
         %{signer: signer} do
      create_room!(signer, "pro-probe", nil)

      assert %{"token" => minor_token, "room_key_epoch" => 0} =
               signer |> issue_token(@minor, "minor", "pro-probe", "guest") |> json_response(200)

      assert %{"room_key" => old_key} =
               signer |> issue_token(@owner, "adult", "pro-probe", "host") |> json_response(200)

      assert %{"room_key_epoch" => 1} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-probe", "nsfw")
               |> json_response(200)

      # The stale Token holder can detect rotation (existing x00d2 path) and then re-Token → 403.
      assert %{"room_key_epoch" => 1} =
               build_conn()
               |> put_req_header("authorization", "Bearer " <> minor_token)
               |> get("/api/v1/rooms/pro-probe/room_key_epoch")
               |> json_response(200)

      assert %{
               "room_key_epoch" => 1,
               "room_key_prev_epoch" => 0,
               "room_key_prev" => prev_key
             } = signer |> issue_token(@owner, "adult", "pro-probe", "host") |> json_response(200)

      # Token JSON carries the key as URL-safe base64 in both fields.
      assert prev_key == old_key

      assert {:ok, room} = Rooms.get("pro-probe")
      assert Rooms.denied_subs(room) == []
      refute Rooms.denied?(room, @minor)
    end

    test "minor host of an all_ages room cannot re-Token after promote; lease untouched",
         %{signer: signer} do
      # Legacy minor-owned all_ages room that is live with the minor as host.
      assert {:ok, "pro-host", _, _} = Rooms.create("pro-host", @minor, "public", "all_ages")

      assert {:ok, %{state: "active", active_host_sub: @minor}} =
               Rooms.activate_as_host("pro-host", @minor)

      # Promotion by the owner at the domain layer (HTTP would gate a minor-tier owner).
      assert {:ok, "nsfw", 1} = Rooms.promote_content_rating("pro-host", @minor, "nsfw")

      assert %{"error" => "content_rating_forbidden"} =
               signer |> issue_token(@minor, "minor", "pro-host", "host") |> json_response(403)

      # Lease clear is a documented non-guarantee (x0147): the stale host row is untouched.
      assert {:ok, %{active_host_sub: @minor}} = Rooms.get_session("pro-host")
    end

    test "gate on the target runs before the room lookup (minor non-owner → 403)",
         %{signer: signer} do
      create_room!(signer, "pro-order", nil)

      for room <- ["pro-order", "pro-order-missing"] do
        assert %{"error" => "content_rating_forbidden"} =
                 build_conn()
                 |> promote(signer, @minor, "minor", room, "nsfw")
                 |> json_response(403)
      end
    end

    test "adult_social → nsfw also rotates; minor catalog hides the promoted room",
         %{signer: signer} do
      create_room!(signer, "pro-cat", nil)
      activate!(signer, "pro-cat")
      assert ["pro-cat"] == catalog_ids(signer, @minor, "minor")

      assert %{"room_key_epoch" => 1} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-cat", "adult_social")
               |> json_response(200)

      assert [] == catalog_ids(signer, @minor, "minor")

      assert %{"content_rating" => "nsfw", "room_key_epoch" => 2} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-cat", "nsfw")
               |> json_response(200)
    end

    test "same rating is idempotent (no rotate); demote is refused (422)", %{signer: signer} do
      create_room!(signer, "pro-idem", "adult_social")

      assert %{"content_rating" => "adult_social", "room_key_epoch" => 0} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-idem", "adult_social")
               |> json_response(200)

      assert %{"error" => "rating_demote_forbidden"} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-idem", "all_ages")
               |> json_response(422)

      assert {:ok, %{content_rating: "adult_social", room_key_epoch: 0}} = Rooms.get("pro-idem")
    end

    test "non-owner is 403 owner_only; unknown room 404; bad rating 422", %{signer: signer} do
      create_room!(signer, "pro-auth", nil)

      assert %{"error" => "owner_only"} =
               build_conn()
               |> promote(signer, @adult, "adult", "pro-auth", "nsfw")
               |> json_response(403)

      assert %{"error" => "room_not_found"} =
               build_conn()
               |> promote(signer, @owner, "adult", "pro-missing", "nsfw")
               |> json_response(404)

      for bad <- ["r18", nil, "ALL_AGES"] do
        assert %{"error" => "invalid_content_rating"} =
                 build_conn()
                 |> promote(signer, @owner, "adult", "pro-auth", bad)
                 |> json_response(422)
      end

      assert {:ok, %{content_rating: "all_ages", room_key_epoch: 0}} = Rooms.get("pro-auth")
    end

    test "minor-tier owner cannot promote to an adult rating (gate on the target)",
         %{signer: signer} do
      create_room!(signer, "pro-minor", nil)

      assert %{"error" => "content_rating_forbidden"} =
               build_conn()
               |> promote(signer, @owner, "minor", "pro-minor", "nsfw")
               |> json_response(403)

      assert {:ok, %{content_rating: "all_ages", room_key_epoch: 0}} = Rooms.get("pro-minor")
    end

    test "Rooms.promote_content_rating/3 domain: owner-only, parse, promote-only" do
      assert {:ok, "dom-pro", _, _} = Rooms.create("dom-pro", @owner, "public", "all_ages")

      assert {:error, :forbidden_host} = Rooms.promote_content_rating("dom-pro", @adult, "nsfw")

      assert {:error, :invalid_content_rating} =
               Rooms.promote_content_rating("dom-pro", @owner, "r18")

      assert {:error, :not_found} = Rooms.promote_content_rating("dom-nope", @owner, "nsfw")
      assert {:ok, "nsfw", 1} = Rooms.promote_content_rating("dom-pro", @owner, "nsfw")
      assert {:ok, "nsfw", 1} = Rooms.promote_content_rating("dom-pro", @owner, "nsfw")

      assert {:error, :rating_demote_forbidden} =
               Rooms.promote_content_rating("dom-pro", @owner, "adult_social")
    end
  end

  # SQL must drop adult rows per bucket: with more newer adult rooms than the public bucket
  # window (`Catalog.public_limit/0`), a minor still sees the older all_ages room.
  test "adult rooms cannot crowd all_ages rooms out of a minor's catalog window", %{
    signer: signer
  } do
    adult_rooms = Catalog.public_limit() + 1
    assert {:ok, "crowd-all", _, _} = Rooms.create("crowd-all", @owner, "public", "all_ages")
    assert {:ok, _} = Rooms.activate_as_host("crowd-all", @owner)

    for i <- 1..adult_rooms do
      id = "crowd-adult-#{i}"
      assert {:ok, ^id, _, _} = Rooms.create(id, @owner, "public", "nsfw")
      assert {:ok, _} = Rooms.activate_as_host(id, @owner)
    end

    # Make the all_ages room the oldest by `updated_at`.
    assert {:ok, %{num_rows: 1}} =
             World.Repo.query("UPDATE rooms SET updated_at = ? WHERE room_id = ?", [
               "2000-01-01 00:00:00",
               "crowd-all"
             ])

    assert ["crowd-all"] == catalog_ids(signer, @minor, "minor")
    # Adult view is still capped by the catalog result limit.
    assert Catalog.result_limit() == length(catalog_ids(signer, @adult, "adult"))
  end
end
