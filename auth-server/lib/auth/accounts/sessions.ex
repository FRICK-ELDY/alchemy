defmodule Auth.Accounts.Sessions do
  @moduledoc """
  Access/refresh session issuance, refresh token rotation, family reuse revocation,
  and logout revocation.

  Guarantees:
  - Refresh token exchange locks the token row (`FOR UPDATE`), revokes the presented token,
    and issues a replacement in the same family within one transaction.
  - Reuse of an already-revoked refresh token after `refresh_token_reuse_grace_seconds`
    revokes the entire token family (committed outside the rolled-back refresh TX).
  - Refresh tokens expire after `refresh_token_inactivity_days` of inactivity.
  - Logout revokes the current access `jti` and, when provided, only a refresh token owned
    by the same `user_id`.

  Non-guarantees: user registration, password verification, ToS consent swap, or email
  verification / password reset (`Auth.Accounts` and `Auth.Accounts.Recovery`).

  Internal implementation unit for `Auth.Accounts`; external callers should use `Auth.Accounts`.
  """

  alias Auth.Accounts
  alias Auth.Accounts.{RefreshToken, TokenRevocation, User}
  alias Auth.{Repo, Token}

  require Ash.Query
  require Logger
  import Ash.Expr

  @doc """
  Issues an access token (and a refresh token when Remember Me is enabled)
  for an already-authenticated user.
  """
  @spec issue_session(User.t(), boolean(), keyword()) ::
          {:ok, Accounts.session()} | {:error, any()}
  def issue_session(%User{} = user, remember_me?, token_opts \\ []) do
    with {:ok, access_token, jti, expires_in} <- Token.generate(user, token_opts) do
      # x007a: access_jti only — Room Token jti is the join correlation key (world/host/client).
      Logger.metadata(access_jti: jti)
      Logger.info("auth session issued access_jti=#{jti}")

      session = %{
        access_token: access_token,
        token_type: "Bearer",
        expires_in: expires_in,
        user: Accounts.user_payload(user)
      }

      if remember_me? do
        with {:ok, refresh_token} <- create_refresh_token(user) do
          {:ok, Map.put(session, :refresh_token, refresh_token)}
        end
      else
        {:ok, session}
      end
    end
  end

  @doc """
  Exchanges a refresh token for a new access token and a rotated refresh token.

  Each successful refresh revokes the presented token and issues a new one in the
  same token family. Reuse of a revoked token after the reuse grace period
  revokes the entire family.

  Tokens expire after `refresh_token_inactivity_days` of inactivity (sliding
  window on `last_used_at`).
  """
  @spec refresh(String.t()) :: {:ok, Accounts.session()} | {:error, :invalid_refresh_token}
  def refresh(refresh_token) when is_binary(refresh_token) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    case Repo.transaction(fn ->
           case fetch_refresh_token_for_update(refresh_token) do
             {:ok, %{revoked_at: revoked_at} = record} when not is_nil(revoked_at) ->
               # Family revoke must commit outside this TX (x002d).
               Repo.rollback({:revoked_reuse, record})

             {:ok, record} ->
               refresh_locked!(record, now)

             _ ->
               Repo.rollback(:invalid_refresh_token)
           end
         end) do
      {:ok, session} ->
        {:ok, session}

      {:error, {:revoked_reuse, record}} ->
        grace_seconds = Application.fetch_env!(:auth, :refresh_token_reuse_grace_seconds)

        if DateTime.diff(now, record.revoked_at, :second) > grace_seconds do
          revoke_refresh_token_family(record.family_id, now)
        end

        {:error, :invalid_refresh_token}

      {:error, :invalid_refresh_token} ->
        {:error, :invalid_refresh_token}

      {:error, _} ->
        {:error, :invalid_refresh_token}
    end
  end

  @doc """
  Revokes the current access token, and the given refresh token when provided
  (only if it belongs to the same user).
  """
  @spec logout(String.t(), String.t(), DateTime.t(), String.t() | nil) ::
          {:ok, TokenRevocation.t()} | {:error, Ash.Error.t()}
  def logout(jti, user_id, expires_at, refresh_token \\ nil) do
    if is_binary(refresh_token), do: revoke_refresh_token(refresh_token, user_id)

    TokenRevocation.revoke(%{
      jti: jti,
      user_id: user_id,
      expires_at: expires_at
    })
  end

  @doc false
  @spec revoke_all_refresh_tokens(Ecto.UUID.t(), DateTime.t()) :: :ok
  def revoke_all_refresh_tokens(user_id, now) do
    RefreshToken
    |> Ash.Query.filter(expr(user_id == ^user_id and is_nil(revoked_at)))
    |> Ash.bulk_update!(:revoke, %{revoked_at: now})

    :ok
  end

  @doc false
  @spec hash_token(String.t()) :: String.t()
  def hash_token(plaintext) do
    :sha256
    |> :crypto.hash(plaintext)
    |> Base.encode16(case: :lower)
  end

  # Caller must already hold a transaction + FOR UPDATE lock on `record`.
  defp refresh_locked!(record, now) do
    with :ok <- ensure_refresh_token_usable(record, now),
         {:ok, %User{status: :active} = user} <- Ash.get(User, record.user_id),
         {:ok, new_refresh_token} <- rotate_refresh_token(record, user, now),
         {:ok, access_token, _jti, expires_in} <- Token.generate(user) do
      %{
        access_token: access_token,
        token_type: "Bearer",
        expires_in: expires_in,
        refresh_token: new_refresh_token,
        user: Accounts.user_payload(user)
      }
    else
      _ -> Repo.rollback(:invalid_refresh_token)
    end
  end

  defp create_refresh_token(user, family_id \\ nil) do
    plaintext = 32 |> :crypto.strong_rand_bytes() |> Base.url_encode64(padding: false)
    now = DateTime.utc_now() |> DateTime.truncate(:second)
    family_id = family_id || Ecto.UUID.generate()

    case RefreshToken.create(%{
           user_id: user.id,
           family_id: family_id,
           token_hash: hash_token(plaintext),
           last_used_at: now
         }) do
      {:ok, _record} -> {:ok, plaintext}
      {:error, error} -> {:error, error}
    end
  end

  defp rotate_refresh_token(record, user, now) do
    case RefreshToken.revoke(record, %{revoked_at: now}) do
      {:ok, _} ->
        create_refresh_token(user, record.family_id)

      {:error, error} ->
        if stale_record_error?(error) do
          {:error, :already_revoked}
        else
          Logger.warning("refresh revoke failed: #{inspect(error)}")
          {:error, :revoke_failed}
        end
    end
  end

  defp stale_record_error?(%Ash.Error.Changes.StaleRecord{}), do: true

  defp stale_record_error?(%{errors: errors}) when is_list(errors) do
    Enum.any?(errors, &stale_record_error?/1)
  end

  defp stale_record_error?(%{error: inner}), do: stale_record_error?(inner)
  defp stale_record_error?(_), do: false

  defp fetch_refresh_token_for_update(plaintext) do
    hash = hash_token(plaintext)

    case RefreshToken
         |> Ash.Query.for_read(:get_by_token_hash, %{token_hash: hash})
         |> Ash.Query.lock("FOR UPDATE")
         |> Ash.read_one() do
      {:ok, nil} ->
        {:error, :not_found}

      {:ok, record} ->
        {:ok, record}

      {:error, error} ->
        if Auth.AshErrors.not_found?(error), do: {:error, :not_found}, else: {:error, error}
    end
  end

  defp get_refresh_token_record(plaintext) do
    RefreshToken.get_by_token_hash(hash_token(plaintext))
  end

  defp ensure_refresh_token_usable(record, now) do
    inactivity_days = Application.fetch_env!(:auth, :refresh_token_inactivity_days)
    deadline = DateTime.add(record.last_used_at, inactivity_days * 86_400, :second)

    cond do
      not is_nil(record.revoked_at) -> {:error, :revoked}
      DateTime.compare(now, deadline) == :gt -> {:error, :expired}
      true -> :ok
    end
  end

  defp revoke_refresh_token_family(family_id, now) do
    RefreshToken
    |> Ash.Query.filter(expr(family_id == ^family_id and is_nil(revoked_at)))
    |> Ash.bulk_update(:revoke, %{revoked_at: now})

    :ok
  end

  defp revoke_refresh_token(plaintext, user_id) do
    now = DateTime.utc_now() |> DateTime.truncate(:second)

    case get_refresh_token_record(plaintext) do
      {:ok, %{user_id: ^user_id, revoked_at: nil} = record} ->
        RefreshToken.revoke(record, %{revoked_at: now})

      _ ->
        :noop
    end
  end
end
