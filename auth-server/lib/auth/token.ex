defmodule Auth.Token do
  @moduledoc """
  JWT access tokens (RS256) for alchemy-platform sessions.
  """

  alias Auth.Accounts.{AgeTier, TokenRevocation, User}
  alias Auth.Token.Keys
  alias Auth.Tos

  @doc """
  Issues a signed access token for the given user.

  Returns `{:ok, token, jti, expires_in}`.

  Options:

    * `:max_exp` — Unix-seconds ceiling for `exp`. The token **never** outlives it, so a flow that
      swaps one access token for another (x014a re-consent) cannot extend the session; there is no
      minimum lifetime: when the ceiling is already reached the result is `{:error, :token_expired}`
      (see `cap_ttl/3`). `expires_in` is the remaining lifetime.
  """
  @spec generate(User.t(), keyword()) ::
          {:ok, String.t(), String.t(), non_neg_integer()} | {:error, any()}
  def generate(%User{} = user, opts \\ []) do
    jti = Ecto.UUID.generate()
    configured_ttl = Application.fetch_env!(:auth, :jwt_ttl_seconds)

    with {:ok, ttl, exp_claim} <-
           cap_ttl(Joken.current_time(), configured_ttl, Keyword.get(opts, :max_exp)) do
      sign(user, jti, ttl, exp_claim)
    end
  end

  defp sign(%User{} = user, jti, ttl, exp_claim) do
    extra_claims =
      Map.merge(exp_claim, %{
        "sub" => user.id,
        "status" => to_string(user.status),
        "jti" => jti,
        "age_tier" => AgeTier.from_birthday(user.birthday),
        # x014a: the version this user last agreed to (not the currently published one);
        # world compares it against its own `required_tos_version`.
        "tos_version" => user.tos_version
      })

    signer = Keys.signer()

    case Joken.generate_and_sign(token_config(), extra_claims, signer) do
      {:ok, token, _claims} -> {:ok, token, jti, ttl}
      {:error, reason} -> {:error, reason}
    end
  end

  @doc """
  Pure lifetime math for `generate/2` (`now` / `max_exp` are Unix seconds).

  Without a ceiling the configured TTL applies and Joken stamps `exp` itself. With one, `exp` is
  `min(now + ttl, max_exp)` and is never rounded **up**: a ceiling at or before `now` is
  `{:error, :token_expired}` (a 1-second floor would let repeated swaps at second boundaries walk
  the expiry forward forever).
  """
  @spec cap_ttl(integer(), pos_integer(), integer() | nil) ::
          {:ok, pos_integer(), map()} | {:error, :token_expired}
  def cap_ttl(_now, configured_ttl, nil), do: {:ok, configured_ttl, %{}}

  def cap_ttl(now, configured_ttl, max_exp) when is_integer(max_exp) do
    exp = min(now + configured_ttl, max_exp)

    if exp > now do
      {:ok, exp - now, %{"exp" => exp}}
    else
      {:error, :token_expired}
    end
  end

  @doc """
  Verifies a bearer token and returns claims when valid.
  """
  @spec verify(String.t()) :: {:ok, map(), User.t()} | {:error, any()}
  def verify(token) when is_binary(token) do
    with {:ok, %{"kid" => kid}} <- peek_kid(token),
         {:ok, signer} <- Keys.signer_for_kid(kid),
         {:ok, claims} <- Joken.verify_and_validate(token_config(), token, signer) do
      verify_claims(claims)
    else
      {:error, :unknown_kid} ->
        {:error, :unknown_kid}

      {:error, reason} ->
        {:error, {:token_validation_failed, reason}}

      other ->
        {:error, {:unexpected_token_validation_result, other}}
    end
  rescue
    error ->
      {:error, {:token_verify_exception, error, __STACKTRACE__}}
  end

  defp peek_kid(token) do
    case Joken.peek_header(token) do
      {:ok, %{"kid" => kid}} when is_binary(kid) and kid != "" ->
        {:ok, %{"kid" => kid}}

      {:ok, _header} ->
        {:error, :missing_kid}

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp token_config do
    ttl = Application.fetch_env!(:auth, :jwt_ttl_seconds)
    issuer = Application.fetch_env!(:auth, :jwt_issuer)
    audience = Application.fetch_env!(:auth, :jwt_audience)

    Joken.Config.default_claims(default_exp: ttl, iss: issuer, aud: audience)
    |> Joken.Config.add_claim("sub", fn -> nil end, &valid_uuid?/1)
    |> Joken.Config.add_claim("status", fn -> nil end, &valid_status?/1)
    |> Joken.Config.add_claim("jti", fn -> nil end, &valid_uuid?/1)
    |> Joken.Config.add_claim("age_tier", fn -> nil end, &AgeTier.valid_claim?/1)
    |> Joken.Config.add_claim("tos_version", fn -> nil end, &Tos.valid_version?/1)
  end

  defp valid_uuid?(value) when is_binary(value) do
    match?({:ok, _}, Ecto.UUID.cast(value))
  end

  defp valid_uuid?(_), do: false

  defp valid_status?(value) when value in ["active", "suspended", "deleted"], do: true
  defp valid_status?(_), do: false

  defp ensure_not_revoked(jti) do
    case TokenRevocation.get_by_jti(jti) do
      {:ok, _} -> {:error, :revoked}
      {:error, error} -> if Auth.AshErrors.not_found?(error), do: :ok, else: {:error, error}
    end
  end

  defp ensure_user_active(user_id) do
    case Ash.get(User, user_id) do
      {:ok, %{status: :active} = user} ->
        {:ok, user}

      {:ok, %{status: :deleted}} ->
        {:error, :unauthorized}

      {:ok, _} ->
        {:error, :forbidden}

      {:error, error} ->
        if Auth.AshErrors.not_found?(error), do: {:error, :unauthorized}, else: {:error, error}
    end
  end

  # Joken validates `age_tier` only when the claim is present; require presence here (x0145).
  # Invalid values are rejected earlier by `AgeTier.valid_claim?/1` on the claim config.
  defp ensure_age_tier(%{"age_tier" => _tier}), do: :ok
  defp ensure_age_tier(_claims), do: {:error, :missing_age_tier}

  # Same presence rule for `tos_version` (x014a); shape is checked by `Tos.valid_version?/1`.
  # Staleness is deliberately NOT checked here: world decides, and a holder of an old
  # version must still authenticate so they can reach the re-consent API.
  defp ensure_tos_version(%{"tos_version" => _version}), do: :ok
  defp ensure_tos_version(_claims), do: {:error, :missing_tos_version}

  defp verify_claims(claims) do
    with {:age_tier, :ok} <- {:age_tier, ensure_age_tier(claims)},
         {:tos_version, :ok} <- {:tos_version, ensure_tos_version(claims)},
         {:revocation, :ok} <- {:revocation, ensure_not_revoked(claims["jti"])},
         {:user, {:ok, user}} <- {:user, ensure_user_active(claims["sub"])} do
      {:ok, claims, user}
    else
      # Guarantee: clauses below must stay exhaustive for every value `ensure_age_tier/1`,
      # `ensure_tos_version/1`, `ensure_not_revoked/1`, and `ensure_user_active/1` can return. Changing those helpers'
      # return shapes without updating this `else` yields `WithClauseError` (no `other ->`:
      # it is type-unreachable today and fails `mix compile --warnings-as-errors`).
      # `verify/1` keeps `other ->` because peek/Joken can yield non-`{:error, _}` values.
      {:age_tier, {:error, reason}} -> {:error, {:token_validation_failed, reason}}
      {:tos_version, {:error, reason}} -> {:error, {:token_validation_failed, reason}}
      {:revocation, {:error, :revoked}} -> {:error, :revoked}
      {:revocation, {:error, error}} -> {:error, {:revocation_check_failed, error}}
      {:user, {:error, :unauthorized}} -> {:error, :unauthorized}
      {:user, {:error, :forbidden}} -> {:error, :forbidden}
      {:user, {:error, error}} -> {:error, {:account_verification_failed, error}}
    end
  end
end
