defmodule WorldWeb.RoomTosVersionTest do
  @moduledoc """
  x014a: JWT `tos_version` vs `required_tos_version` gate on `POST /rooms/:id/tokens`
  (Room Token + Allocation Token), over the real HTTP stack.

  `async: false`: tests change `:required_tos_version` / `:allow_anon_tokens` globally.
  """
  use WorldWeb.ConnCase, async: false

  alias World.TestAuthHelpers

  @owner "a1a1a1a1-a1a1-a1a1-a1a1-a1a1a1a1a1a1"
  @user "b2b2b2b2-b2b2-b2b2-b2b2-b2b2b2b2b2b2"

  setup do
    %{signer: signer} = TestAuthHelpers.install_test_auth!()
    prev_required = Application.get_env(:world, :required_tos_version)
    prev_anon = Application.get_env(:world, :allow_anon_tokens)
    Application.put_env(:world, :required_tos_version, "2026-07-03")

    on_exit(fn ->
      restore(:required_tos_version, prev_required)
      restore(:allow_anon_tokens, prev_anon)
    end)

    %{signer: signer}
  end

  defp restore(key, nil), do: Application.delete_env(:world, key)
  defp restore(key, value), do: Application.put_env(:world, key, value)

  defp token_params(extra) do
    Map.put_new(
      extra,
      :session_pub,
      Base.url_encode64(:crypto.strong_rand_bytes(32), padding: false)
    )
  end

  defp create_room!(signer, room_id) do
    build_conn()
    |> TestAuthHelpers.put_auth(signer, @owner)
    |> post("/api/v1/rooms", %{room_id: room_id, visibility: "public"})
    |> json_response(201)
  end

  defp issue(conn, room_id, role \\ "guest"),
    do: post(conn, "/api/v1/rooms/#{room_id}/tokens", token_params(%{role: role}))

  test "matching tos_version gets Room Token + Allocation Token", %{signer: signer} do
    create_room!(signer, "tos-ok")

    assert %{"token" => _, "allocation_token" => alloc, "room_key" => _} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, @user, tos_version: "2026-07-03")
             |> issue("tos-ok")
             |> json_response(200)

    assert alloc != ""
  end

  test "stale / newer / missing tos_version is 403 and yields no Token or Allocation material",
       %{signer: signer} do
    create_room!(signer, "tos-stale")

    for opts <- [
          [tos_version: "2020-01-01"],
          [tos_version: "2099-01-01"],
          [tos_version: nil]
        ],
        role <- ["guest", "host"] do
      body =
        build_conn()
        |> TestAuthHelpers.put_auth(signer, @owner, opts)
        |> issue("tos-stale", role)
        |> json_response(403)

      assert body == %{"error" => "tos_reconsent_required"}
    end
  end

  test "the Terms gate runs before any room lookup (no room existence oracle)", %{signer: signer} do
    assert %{"error" => "tos_reconsent_required"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, @user, tos_version: "2020-01-01")
             |> issue("no-such-room")
             |> json_response(403)

    # With consent the same call reaches the room lookup.
    assert %{"error" => "room_not_found"} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, @user)
             |> issue("no-such-room")
             |> json_response(404)
  end

  test "raising required_tos_version re-gates previously fine JWTs; re-consent restores access",
       %{signer: signer} do
    create_room!(signer, "tos-bump")

    conn_with = fn version ->
      build_conn() |> TestAuthHelpers.put_auth(signer, @user, tos_version: version)
    end

    assert conn_with.("2026-07-03") |> issue("tos-bump") |> json_response(200)

    Application.put_env(:world, :required_tos_version, "2026-12-01")

    assert %{"error" => "tos_reconsent_required"} =
             conn_with.("2026-07-03") |> issue("tos-bump") |> json_response(403)

    # A JWT re-issued by auth after re-consent carries the new version.
    assert conn_with.("2026-12-01") |> issue("tos-bump") |> json_response(200)
  end

  test "an unset / empty required version refuses everyone (fail-closed)", %{signer: signer} do
    create_room!(signer, "tos-unset")

    for required <- [nil, ""] do
      if is_nil(required),
        do: Application.delete_env(:world, :required_tos_version),
        else: Application.put_env(:world, :required_tos_version, required)

      assert %{"error" => "tos_reconsent_required"} =
               build_conn()
               |> TestAuthHelpers.put_auth(signer, @user, tos_version: "2026-07-03")
               |> issue("tos-unset")
               |> json_response(403)
    end
  end

  test "only Token issue is gated: catalog stays readable for a stale holder", %{signer: signer} do
    create_room!(signer, "tos-catalog")

    assert %{"rooms" => _} =
             build_conn()
             |> TestAuthHelpers.put_auth(signer, @user, tos_version: "2020-01-01")
             |> get("/api/v1/rooms")
             |> json_response(200)
  end

  test "anon tokens (no JWT) are not gated while enabled; refused when disabled", %{
    signer: signer
  } do
    create_room!(signer, "tos-anon")
    Application.put_env(:world, :allow_anon_tokens, true)

    assert %{"token" => _} =
             build_conn()
             |> post(
               "/api/v1/rooms/tos-anon/tokens",
               token_params(%{sub: "anon", role: "guest"})
             )
             |> json_response(200)

    Application.put_env(:world, :allow_anon_tokens, false)

    assert build_conn()
           |> post(
             "/api/v1/rooms/tos-anon/tokens",
             token_params(%{sub: "anon", role: "guest"})
           )
           |> json_response(401)
  end
end
