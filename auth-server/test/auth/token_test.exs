defmodule Auth.TokenTest do
  use Auth.DataCase, async: true

  import Auth.AccountsFixtures

  alias Auth.Accounts
  alias Auth.Token
  alias Auth.Token.Keys

  setup do
    %{user: user_fixture(%{email: "token@example.com"})}
  end

  test "generates and verifies a token", %{user: user} do
    ttl = Application.fetch_env!(:auth, :jwt_ttl_seconds)
    assert {:ok, token, _jti, ^ttl} = Token.generate(user)
    assert {:ok, claims, verified_user} = Token.verify(token)
    assert claims["sub"] == user.id
    assert verified_user.id == user.id
    assert claims["status"] == "active"
    assert claims["age_tier"] == "adult"
    assert claims["iss"] == "alchemy-auth"
    assert claims["aud"] == "alchemy-platform"
    assert is_binary(claims["jti"])
    refute Map.has_key?(claims, "birthday")
    refute Map.has_key?(claims, "p2p_allowed")
  end

  test "embeds age_tier minor for 13-17 birthdays" do
    birthday = Date.utc_today() |> Date.shift(year: -15)
    user = user_fixture(%{email: "minor-token@example.com", birthday: birthday})

    assert {:ok, token, _jti, _} = Token.generate(user)
    assert {:ok, claims, _} = Token.verify(token)
    assert claims["age_tier"] == "minor"
    refute Map.has_key?(claims, "birthday")
    refute Map.has_key?(claims, "p2p_allowed")
  end

  test "rejects tokens missing age_tier", %{user: user} do
    assert {:ok, token, _} = sign_access_token(user, %{})
    assert {:error, {:token_validation_failed, :missing_age_tier}} = Token.verify(token)
  end

  test "rejects tokens with invalid age_tier", %{user: user} do
    assert {:ok, token, _} = sign_access_token(user, %{"age_tier" => "child"})
    assert {:error, {:token_validation_failed, _reason}} = Token.verify(token)
  end

  test "embeds the user's agreed tos_version (x014a)", %{user: user} do
    assert {:ok, token, _jti, _} = Token.generate(user)
    assert {:ok, claims, _} = Token.verify(token)
    assert claims["tos_version"] == user.tos_version
    assert claims["tos_version"] == Auth.Tos.current_version()
  end

  test "an older agreed tos_version still verifies (staleness is world's call)", %{user: user} do
    stale = %{user | tos_version: "2020-01-01"}
    assert {:ok, token, _jti, _} = Token.generate(stale)
    assert {:ok, %{"tos_version" => "2020-01-01"}, _} = Token.verify(token)
  end

  describe "cap_ttl/3 (re-consent swap lifetime · x014a)" do
    test "without a ceiling the configured TTL applies" do
      assert {:ok, 900, %{}} = Token.cap_ttl(1_000, 900, nil)
    end

    test "exp is min(now + ttl, max_exp) and never rounded up" do
      assert {:ok, 900, %{"exp" => 1_900}} = Token.cap_ttl(1_000, 900, 5_000)
      assert {:ok, 30, %{"exp" => 1_030}} = Token.cap_ttl(1_000, 900, 1_030)
      assert {:ok, 1, %{"exp" => 1_001}} = Token.cap_ttl(1_000, 900, 1_001)
    end

    test "a ceiling at or before now has no lifetime left (no 1-second floor)" do
      assert {:error, :token_expired} = Token.cap_ttl(1_000, 900, 1_000)
      assert {:error, :token_expired} = Token.cap_ttl(1_000, 900, 999)
      assert {:error, :token_expired} = Token.cap_ttl(1_000, 900, 0)
    end

    test "generate/2 refuses an exhausted ceiling and signs the capped exp", %{user: user} do
      now = Joken.current_time()
      assert {:error, :token_expired} = Token.generate(user, max_exp: now - 1)

      assert {:ok, token, _jti, ttl} = Token.generate(user, max_exp: now + 60)
      assert ttl in 59..60
      assert {:ok, %{"exp" => exp}, _user} = Token.verify(token)
      assert exp == now + 60
    end
  end

  test "rejects tokens missing tos_version", %{user: user} do
    assert {:ok, token, _} = sign_access_token(user, %{"age_tier" => "adult"})
    assert {:error, {:token_validation_failed, :missing_tos_version}} = Token.verify(token)
  end

  for {label, value} <- [
        {"nil", nil},
        {"empty", ""},
        {"non-string", 20_260_703},
        {"padded", " 2026-07-03"},
        {"oversized", String.duplicate("v", 65)}
      ] do
    test "rejects tokens with #{label} tos_version", %{user: user} do
      assert {:ok, token, _} =
               sign_access_token(user, %{"age_tier" => "adult", "tos_version" => unquote(value)})

      assert {:error, {:token_validation_failed, _reason}} = Token.verify(token)
    end
  end

  test "rejects tokens with nil age_tier", %{user: user} do
    assert {:ok, token, _} = sign_access_token(user, %{"age_tier" => nil})
    assert {:error, {:token_validation_failed, _reason}} = Token.verify(token)
  end

  defp sign_access_token(user, claim_overrides) do
    ttl = Application.fetch_env!(:auth, :jwt_ttl_seconds)
    issuer = Application.fetch_env!(:auth, :jwt_issuer)
    audience = Application.fetch_env!(:auth, :jwt_audience)

    config =
      Joken.Config.default_claims(default_exp: ttl, iss: issuer, aud: audience)
      |> Joken.Config.add_claim("sub", fn -> nil end, fn _ -> true end)
      |> Joken.Config.add_claim("status", fn -> nil end, fn _ -> true end)
      |> Joken.Config.add_claim("jti", fn -> nil end, fn _ -> true end)

    claims =
      Map.merge(
        %{
          "sub" => user.id,
          "status" => "active",
          "jti" => Ecto.UUID.generate()
        },
        claim_overrides
      )

    Joken.generate_and_sign(config, claims, Keys.signer())
  end

  test "includes kid in JWT header matching JWKS", %{user: user} do
    assert {:ok, token, _jti, _} = Token.generate(user)

    [header_b64 | _] = String.split(token, ".")
    header = header_b64 |> Base.url_decode64!(padding: false) |> Jason.decode!()
    jwk_kid = Keys.jwks() |> Map.fetch!("keys") |> List.first() |> Map.fetch!("kid")

    assert header["kid"] == jwk_kid
  end

  test "rejects revoked token", %{user: user} do
    assert {:ok, token, jti, _expires_in} = Token.generate(user)
    expires_at = DateTime.utc_now() |> DateTime.add(86_400, :second)

    assert {:ok, _} = Accounts.logout(jti, user.id, expires_at)
    assert {:error, :revoked} = Token.verify(token)
  end

  test "rejects token with unknown kid", %{user: user} do
    jwk = JOSE.JWK.generate_key({:rsa, 2048})
    {_type, pem} = JOSE.JWK.to_pem(jwk)
    foreign_signer = Joken.Signer.create("RS256", %{"pem" => pem}, %{"kid" => "foreign-kid"})

    extra_claims = %{
      "sub" => user.id,
      "status" => "active",
      "jti" => Ecto.UUID.generate(),
      "age_tier" => "adult"
    }

    ttl = Application.fetch_env!(:auth, :jwt_ttl_seconds)
    issuer = Application.fetch_env!(:auth, :jwt_issuer)
    audience = Application.fetch_env!(:auth, :jwt_audience)

    config =
      Joken.Config.default_claims(default_exp: ttl, iss: issuer, aud: audience)
      |> Joken.Config.add_claim("sub", fn -> nil end, fn _ -> true end)
      |> Joken.Config.add_claim("status", fn -> nil end, fn _ -> true end)
      |> Joken.Config.add_claim("jti", fn -> nil end, fn _ -> true end)
      |> Joken.Config.add_claim("age_tier", fn -> nil end, fn _ -> true end)

    assert {:ok, token, _} = Joken.generate_and_sign(config, extra_claims, foreign_signer)
    assert {:error, :unknown_kid} = Token.verify(token)
  end
end
