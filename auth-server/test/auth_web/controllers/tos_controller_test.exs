defmodule AuthWeb.TosControllerTest do
  @moduledoc """
  x014a: `GET|POST /api/v1/auth/tos` Terms re-consent.

  `async: false`: one test publishes a different Terms version by mutating the global
  `:auth` application env, which would race with every other test reading it.
  """
  use AuthWeb.ConnCase, async: false

  import Auth.AccountsFixtures

  alias Auth.Accounts

  @stale_version "2020-01-01"

  setup do
    user = user_fixture(%{username: "tos_user", email: "tos@example.com"})
    %{user: user}
  end

  defp login_conn(identifier) do
    body =
      build_conn()
      |> post(~p"/api/v1/auth/login", %{
        "identifier" => identifier,
        "password" => default_password(),
        "remember_me" => true
      })
      |> json_response(200)

    {put_req_header(build_conn(), "authorization", "Bearer " <> body["access_token"]), body}
  end

  defp claims_of(token) do
    [_h, payload, _s] = String.split(token, ".")
    payload |> Base.url_decode64!(padding: false) |> Jason.decode!()
  end

  # Simulates a user who agreed to an older Terms version before the publish.
  defp downgrade_tos!(user, version) do
    Ecto.Adapters.SQL.query!(
      Auth.Repo,
      "UPDATE users SET tos_version = $1, tos_agreed_at = $2 WHERE id = $3",
      [version, ~U[2020-01-01 00:00:00Z], Ecto.UUID.dump!(user.id)]
    )

    :ok
  end

  defp stored_tos(user) do
    %{tos_version: v, tos_agreed_at: at} = Accounts.get_user!(user.id)
    {v, at}
  end

  test "login / refresh JWT carries the version the user agreed to, not the published one",
       %{user: user} do
    :ok = downgrade_tos!(user, @stale_version)
    {_conn, body} = login_conn("tos@example.com")
    assert claims_of(body["access_token"])["tos_version"] == @stale_version

    refresh_body =
      build_conn()
      |> post(~p"/api/v1/auth/refresh", %{"refresh_token" => body["refresh_token"]})
      |> json_response(200)

    assert claims_of(refresh_body["access_token"])["tos_version"] == @stale_version
  end

  test "stale holder is still authenticated (can reach /me and /tos)", %{user: user} do
    :ok = downgrade_tos!(user, @stale_version)
    {conn, _} = login_conn("tos@example.com")

    assert conn |> get(~p"/api/v1/auth/me") |> json_response(200)
    assert conn |> get(~p"/api/v1/auth/tos") |> json_response(200)
  end

  test "GET /tos returns the published version and its version-fixed URL" do
    {conn, _} = login_conn("tos@example.com")

    assert %{"tos_version" => version, "tos_url" => url} =
             conn |> get(~p"/api/v1/auth/tos") |> json_response(200)

    assert version == Auth.Tos.current_version()
    assert url == Auth.Tos.current_url()
    assert String.contains?(url, version)
  end

  test "GET /tos requires authentication" do
    assert build_conn() |> get(~p"/api/v1/auth/tos") |> json_response(401)
  end

  test "stale holder can re-consent; new JWT carries the published version; refresh follows",
       %{user: user} do
    :ok = downgrade_tos!(user, @stale_version)
    {conn, login_body} = login_conn("tos@example.com")
    current = Auth.Tos.current_version()

    body =
      conn
      |> post(~p"/api/v1/auth/tos", %{"tos_version" => current, "tos_agreed" => true})
      |> json_response(200)

    assert %{"access_token" => token, "token_type" => "Bearer", "user" => %{"user_id" => _}} =
             body

    assert claims_of(token)["tos_version"] == current
    refute Map.has_key?(body, "refresh_token")
    assert {^current, %DateTime{} = agreed_at} = stored_tos(user)
    assert DateTime.compare(agreed_at, ~U[2021-01-01 00:00:00Z]) == :gt

    # Existing refresh token stays valid and now mints the updated version.
    refreshed =
      build_conn()
      |> post(~p"/api/v1/auth/refresh", %{"refresh_token" => login_body["refresh_token"]})
      |> json_response(200)

    assert claims_of(refreshed["access_token"])["tos_version"] == current
  end

  test "presented version differs from published → 409 with latest version + URL, history untouched",
       %{user: user} do
    :ok = downgrade_tos!(user, @stale_version)
    before = stored_tos(user)
    {conn, _} = login_conn("tos@example.com")
    current = Auth.Tos.current_version()
    url = Auth.Tos.current_url()

    assert %{
             "tos_version" => ^current,
             "tos_url" => ^url,
             "errors" => %{"code" => "tos_version_stale"}
           } =
             conn
             |> post(~p"/api/v1/auth/tos", %{"tos_version" => "2019-01-01", "tos_agreed" => true})
             |> json_response(409)

    assert stored_tos(user) == before
  end

  test "consent for shown version A is never recorded as newer version B", %{user: user} do
    {conn, _} = login_conn("tos@example.com")
    shown = Auth.Tos.current_version()

    # Publish B after the client displayed A.
    prev_version = Application.fetch_env!(:auth, :tos_version)
    prev_url = Application.fetch_env!(:auth, :tos_url)

    # Register the restore first so a failing put_env can never leak the global change.
    on_exit(fn ->
      Application.put_env(:auth, :tos_version, prev_version)
      Application.put_env(:auth, :tos_url, prev_url)
    end)

    Application.put_env(:auth, :tos_version, "2099-01-01")
    Application.put_env(:auth, :tos_url, "https://example.test/terms/2099-01-01")

    before = stored_tos(user)

    assert %{
             "tos_version" => "2099-01-01",
             "tos_url" => "https://example.test/terms/2099-01-01"
           } =
             conn
             |> post(~p"/api/v1/auth/tos", %{"tos_version" => shown, "tos_agreed" => true})
             |> json_response(409)

    assert stored_tos(user) == before

    # Only an explicit second act on the re-presented version B records B.
    assert %{"access_token" => token} =
             conn
             |> post(~p"/api/v1/auth/tos", %{"tos_version" => "2099-01-01", "tos_agreed" => true})
             |> json_response(200)

    assert claims_of(token)["tos_version"] == "2099-01-01"
    assert {"2099-01-01", _} = stored_tos(user)
  end

  test "action rejects a stale version even if the controller check were bypassed", %{user: user} do
    before = stored_tos(user)

    assert {:error, %Ash.Error.Invalid{errors: errors}} =
             Auth.Accounts.User.accept_tos(user, %{tos_version: "2019-01-01", tos_agreed: true})

    # The controller maps exactly this shape to 409 (defense in depth), so pin it.
    assert Enum.any?(
             errors,
             &match?(%Ash.Error.Changes.InvalidArgument{field: :tos_version}, &1)
           )

    assert stored_tos(user) == before
  end

  describe "re-consent is a swap, not a renewal" do
    test "the re-issued JWT never outlives the presented one (even when chained)", %{user: user} do
      :ok = downgrade_tos!(user, @stale_version)
      current = Auth.Tos.current_version()
      presented_exp = System.system_time(:second) + 30

      {:ok, short_token, _jti, ttl} = Auth.Token.generate(user, max_exp: presented_exp)
      assert ttl in 29..30
      assert claims_of(short_token)["exp"] == presented_exp

      conn = put_req_header(build_conn(), "authorization", "Bearer " <> short_token)

      body =
        conn
        |> post(~p"/api/v1/auth/tos", %{"tos_version" => current, "tos_agreed" => true})
        |> json_response(200)

      assert claims_of(body["access_token"])["exp"] <= presented_exp
      assert body["expires_in"] <= 30

      # Chaining POST /tos with each returned token cannot walk the expiry forward.
      Enum.reduce(1..3, body["access_token"], fn _, token ->
        next =
          build_conn()
          |> put_req_header("authorization", "Bearer " <> token)
          |> post(~p"/api/v1/auth/tos", %{"tos_version" => current, "tos_agreed" => true})
          |> json_response(200)

        assert claims_of(next["access_token"])["exp"] <= presented_exp
        next["access_token"]
      end)
    end

    test "the presented JWT is revoked: a swap cannot be forked into parallel tokens" do
      {conn, login_body} = login_conn("tos@example.com")
      current = Auth.Tos.current_version()
      params = %{"tos_version" => current, "tos_agreed" => true}

      assert %{"access_token" => new_token} =
               conn |> post(~p"/api/v1/auth/tos", params) |> json_response(200)

      # Same (now revoked) token cannot mint a second one nor reach any other route.
      assert conn |> post(~p"/api/v1/auth/tos", params) |> json_response(401)
      assert conn |> get(~p"/api/v1/auth/me") |> json_response(401)

      # The replacement works, and the user's refresh token is unaffected.
      assert build_conn()
             |> put_req_header("authorization", "Bearer " <> new_token)
             |> get(~p"/api/v1/auth/me")
             |> json_response(200)

      assert build_conn()
             |> post(~p"/api/v1/auth/refresh", %{"refresh_token" => login_body["refresh_token"]})
             |> json_response(200)
    end

    test "the swap is atomic: an exhausted ceiling records no consent and revokes nothing",
         %{user: user} do
      :ok = downgrade_tos!(user, @stale_version)
      before = stored_tos(user)
      jti = Ecto.UUID.generate()
      claims = %{"exp" => System.system_time(:second) - 1, "jti" => jti}

      assert {:error, :token_expired} =
               Accounts.accept_tos(
                 Accounts.get_user!(user.id),
                 Auth.Tos.current_version(),
                 claims
               )

      assert stored_tos(user) == before
      assert {:error, _not_found} = Auth.Accounts.TokenRevocation.get_by_jti(jti)
    end

    test "an already revoked jti cannot be swapped again and records nothing", %{user: user} do
      :ok = downgrade_tos!(user, @stale_version)
      before = stored_tos(user)
      exp = System.system_time(:second) + 60
      jti = Ecto.UUID.generate()

      {:ok, _} =
        Auth.Accounts.TokenRevocation.revoke(%{
          jti: jti,
          user_id: user.id,
          expires_at: DateTime.from_unix!(exp)
        })

      assert {:error, :revoked} =
               Accounts.accept_tos(Accounts.get_user!(user.id), Auth.Tos.current_version(), %{
                 "exp" => exp,
                 "jti" => jti
               })

      assert stored_tos(user) == before
    end

    test "a user that is no longer active cannot swap", %{user: user} do
      :ok = downgrade_tos!(user, @stale_version)
      before = stored_tos(user)
      {:ok, _} = Auth.Accounts.User.deactivate(Accounts.get_user!(user.id))

      assert {:error, :invalid_token_claims} =
               Accounts.accept_tos(user, Auth.Tos.current_version(), %{
                 "exp" => System.system_time(:second) + 60,
                 "jti" => Ecto.UUID.generate()
               })

      assert stored_tos(user) == before
    end

    test "an already-agreed user retrying is idempotent (no second write)", %{user: user} do
      # Agreed to the current version a while ago: a rewrite would move `tos_agreed_at`.
      past = ~U[2024-01-02 03:04:05Z]

      Ecto.Adapters.SQL.query!(
        Auth.Repo,
        "UPDATE users SET tos_version = $1, tos_agreed_at = $2 WHERE id = $3",
        [Auth.Tos.current_version(), past, Ecto.UUID.dump!(user.id)]
      )

      {conn, _} = login_conn("tos@example.com")
      current = Auth.Tos.current_version()
      before = stored_tos(user)
      assert {^current, %DateTime{} = at} = before
      assert DateTime.compare(at, past) == :eq

      assert %{"access_token" => token} =
               conn
               |> post(~p"/api/v1/auth/tos", %{"tos_version" => current, "tos_agreed" => true})
               |> json_response(200)

      assert claims_of(token)["tos_version"] == current
      assert stored_tos(user) == before
    end
  end

  test "422 unless consent is an explicit true with a version; history untouched", %{user: user} do
    before = stored_tos(user)
    {conn, _} = login_conn("tos@example.com")
    current = Auth.Tos.current_version()

    for params <- [
          %{},
          %{"tos_version" => current},
          %{"tos_agreed" => true},
          %{"tos_version" => current, "tos_agreed" => false},
          %{"tos_version" => current, "tos_agreed" => "true"},
          %{"tos_version" => "", "tos_agreed" => true},
          %{"tos_version" => 20_260_703, "tos_agreed" => true}
        ] do
      assert %{"errors" => %{"fields" => %{"tos_version" => _, "tos_agreed" => _}}} =
               conn |> post(~p"/api/v1/auth/tos", params) |> json_response(422)
    end

    assert stored_tos(user) == before
  end

  test "POST /tos requires authentication" do
    conn =
      post(build_conn(), ~p"/api/v1/auth/tos", %{
        "tos_version" => Auth.Tos.current_version(),
        "tos_agreed" => true
      })

    assert json_response(conn, 401)
  end
end
