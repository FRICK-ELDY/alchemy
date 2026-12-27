defmodule Auth.Accounts.Recovery do
  @moduledoc """
  Email verification, password reset/change, account deactivation, and single-use
  `AccountToken` lifecycle.

  Guarantees:
  - Creating a new `AccountToken` invalidates any prior unused, unexpired tokens for the
    same user and purpose.
  - `verify_email/1` and `reset_password/2` lock the token row (`FOR UPDATE`), verify
    usability and user status, and consume the token atomically inside one transaction.
  - `reset_password/2`, `change_password/3`, and `deactivate_account/4` revoke all
    outstanding refresh tokens for the user within the same transaction, so a failed
    revocation rolls the whole operation back.
  - `resend_verification_email/1` and `request_password_reset/1` always return `:ok` to
    avoid account enumeration.

  Non-guarantees: login/session issuance, refresh token rotation (`Auth.Accounts.Sessions`),
  or ToS re-consent swap (`Auth.Accounts`).

  Internal implementation unit for `Auth.Accounts`; external callers should use `Auth.Accounts`.
  """

  alias Auth.Accounts.{AccountToken, Sessions, User, UserNotifier}
  alias Auth.{Password, Repo}

  require Ash.Query
  require Logger
  import Ash.Expr

  @doc "Verify a user's email address using a single-use verification token."
  @spec verify_email(String.t()) :: :ok | {:error, :invalid_token}
  def verify_email(token) when is_binary(token) do
    now = utc_now()

    case Repo.transaction(fn ->
           with {:ok, record} <- fetch_account_token(token, :email_verification),
                :ok <- ensure_account_token_usable(record, now),
                {:ok, user} <- Ash.get(User, record.user_id),
                :ok <- ensure_user_verifiable(user),
                {:ok, _} <- consume_account_token(record, now),
                {:ok, _} <- User.verify_email(user) do
             :ok
           else
             _ -> Repo.rollback(:invalid_token)
           end
         end) do
      {:ok, :ok} -> :ok
      {:error, :invalid_token} -> {:error, :invalid_token}
      {:error, _} -> {:error, :invalid_token}
    end
  end

  @doc "Resend a verification email if an active, unverified account exists for `email`."
  @spec resend_verification_email(String.t()) :: :ok
  def resend_verification_email(email) when is_binary(email) do
    case User.get_by_email(email) do
      {:ok, %User{status: :active, email_verified_at: nil} = user} ->
        _ = deliver_verification_email(user)
        :ok

      _ ->
        :ok
    end
  end

  @doc "Send password reset instructions if an active account exists for `email`."
  @spec request_password_reset(String.t()) :: :ok
  def request_password_reset(email) when is_binary(email) do
    case User.get_by_email(email) do
      {:ok, %User{status: :active} = user} ->
        _ = deliver_password_reset_email(user)
        :ok

      _ ->
        :ok
    end
  end

  @doc "Reset password using a single-use reset token and revoke all refresh tokens."
  @spec reset_password(String.t(), String.t()) ::
          :ok | {:error, :invalid_token} | {:error, Ash.Error.t()}
  def reset_password(token, password) when is_binary(token) and is_binary(password) do
    now = utc_now()

    case Repo.transaction(fn ->
           with {:ok, record} <- fetch_account_token(token, :password_reset),
                :ok <- ensure_account_token_usable(record, now),
                {:ok, user} <- Ash.get(User, record.user_id),
                :ok <- ensure_user_active(user),
                {:ok, _} <- User.change_password(user, %{password: password}),
                {:ok, _} <- consume_account_token(record, now),
                :ok <- Sessions.revoke_all_refresh_tokens(user.id, now) do
             :ok
           else
             {:error, %Ash.Error.Invalid{} = error} -> Repo.rollback(error)
             _ -> Repo.rollback(:invalid_token)
           end
         end) do
      {:ok, :ok} ->
        :ok

      {:error, %Ash.Error.Invalid{} = error} ->
        {:error, error}

      {:error, :invalid_token} ->
        {:error, :invalid_token}

      {:error, error} ->
        # Not the token's fault (e.g. refresh tokens could not be revoked): the answer stays the
        # same, but operators must see it. Class of the reason only.
        Logger.error("password reset rolled back reason=#{Auth.AshErrors.reason(error)}")
        {:error, :invalid_token}
    end
  end

  @doc "Change password after verifying `current_password` and revoke all refresh tokens."
  @spec change_password(User.t(), String.t(), String.t()) ::
          :ok | {:error, :invalid_credentials} | {:error, Ash.Error.t()}
  def change_password(%User{} = user, current_password, new_password)
      when is_binary(current_password) and is_binary(new_password) do
    cond do
      user.status != :active ->
        {:error, :invalid_credentials}

      not Password.verify(current_password, user.password_hash) ->
        {:error, :invalid_credentials}

      true ->
        case Repo.transaction(fn ->
               case User.change_password(user, %{password: new_password}) do
                 {:ok, _} ->
                   Sessions.revoke_all_refresh_tokens(user.id, utc_now())
                   :ok

                 {:error, error} ->
                   Repo.rollback(error)
               end
             end) do
          {:ok, :ok} -> :ok
          {:error, error} -> {:error, error}
        end
    end
  end

  @doc """
  Deactivate an account, revoking all refresh tokens and the current access token.

  If any revocation fails, the whole deactivation is rolled back and `{:error, _}` is returned.
  Raises when no DB connection is available to begin the transaction (nothing is changed).
  """
  @spec deactivate_account(User.t(), String.t(), DateTime.t(), String.t() | nil) ::
          :ok | {:error, term()}
  def deactivate_account(%User{} = user, jti, expires_at, refresh_token \\ nil) do
    now = utc_now()

    case Repo.transaction(fn ->
           with {:ok, _} <- User.deactivate(user),
                :ok <-
                  Sessions.revoke_for_deactivation(jti, user.id, expires_at, refresh_token, now) do
             :ok
           else
             {:error, error} -> Repo.rollback(error)
           end
         end) do
      {:ok, :ok} ->
        :ok

      {:error, error} ->
        # Class of the reason only: error messages can contain token hashes.
        Logger.error("account deactivation rolled back reason=#{Auth.AshErrors.reason(error)}")
        {:error, error}
    end
  end

  @doc false
  @spec deliver_verification_email(User.t()) :: {:ok, term()} | {:error, term()} | :ok
  def deliver_verification_email(%User{email_verified_at: nil} = user) do
    case create_account_token(user, :email_verification) do
      {:ok, token} ->
        UserNotifier.deliver_verification_email(user, token)

      {:error, reason} ->
        Logger.error("failed to create email verification token: #{inspect(reason)}")
        {:error, reason}
    end
  end

  def deliver_verification_email(_user), do: :ok

  @doc false
  @spec create_account_token_for_test(User.t(), :email_verification | :password_reset, keyword()) ::
          {:ok, String.t()} | {:error, term()}
  def create_account_token_for_test(%User{} = user, purpose, opts \\ [])
      when purpose in [:email_verification, :password_reset] do
    expires_at = Keyword.get(opts, :expires_at)
    create_account_token(user, purpose, expires_at)
  end

  # ---------------------------------------------------------------------------
  # Private
  # ---------------------------------------------------------------------------

  defp deliver_password_reset_email(%User{} = user) do
    case create_account_token(user, :password_reset) do
      {:ok, token} ->
        UserNotifier.deliver_password_reset_email(user, token)

      {:error, reason} ->
        Logger.error("failed to create password reset token: #{inspect(reason)}")
        {:error, reason}
    end
  end

  defp create_account_token(%User{} = user, purpose, expires_at \\ nil) do
    invalidate_pending_account_tokens(user.id, purpose)

    plaintext = 32 |> :crypto.strong_rand_bytes() |> Base.url_encode64(padding: false)
    now = utc_now()
    expires_at = expires_at || account_token_expires_at(purpose, now)

    case AccountToken.create(%{
           user_id: user.id,
           token_hash: Sessions.hash_token(plaintext),
           purpose: purpose,
           expires_at: expires_at
         }) do
      {:ok, _record} -> {:ok, plaintext}
      {:error, error} -> {:error, error}
    end
  end

  defp invalidate_pending_account_tokens(user_id, purpose) do
    now = utc_now()

    AccountToken
    |> Ash.Query.filter(
      expr(user_id == ^user_id and purpose == ^purpose and is_nil(used_at) and expires_at > ^now)
    )
    |> Ash.bulk_update!(:consume, %{used_at: now})

    :ok
  end

  defp fetch_account_token(plaintext, purpose) do
    hash = Sessions.hash_token(plaintext)

    case AccountToken
         |> Ash.Query.for_read(:get_by_token_hash, %{token_hash: hash, purpose: purpose})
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

  defp ensure_account_token_usable(record, now) do
    cond do
      not is_nil(record.used_at) -> {:error, :used}
      DateTime.compare(now, record.expires_at) != :lt -> {:error, :expired}
      true -> :ok
    end
  end

  defp consume_account_token(record, now) do
    AccountToken.consume(record, %{used_at: now})
  end

  defp ensure_user_verifiable(%User{status: :active, email_verified_at: nil}), do: :ok
  defp ensure_user_verifiable(%User{status: :active}), do: {:error, :already_verified}
  defp ensure_user_verifiable(_user), do: {:error, :inactive}

  defp ensure_user_active(%User{status: :active}), do: :ok
  defp ensure_user_active(_user), do: {:error, :inactive}

  defp account_token_expires_at(:email_verification, now) do
    hours = Application.fetch_env!(:auth, :email_verification_token_ttl_hours)
    DateTime.add(now, hours * 3_600, :second)
  end

  defp account_token_expires_at(:password_reset, now) do
    hours = Application.fetch_env!(:auth, :password_reset_token_ttl_hours)
    DateTime.add(now, hours * 3_600, :second)
  end

  defp utc_now do
    DateTime.utc_now() |> DateTime.truncate(:second)
  end
end
