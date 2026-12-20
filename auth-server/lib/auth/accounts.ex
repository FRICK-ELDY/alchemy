defmodule Auth.Accounts do
  @moduledoc """
  Authentication facade: register, login, ToS re-consent swap, session refresh/logout,
  and email verification / password recovery / account deactivation.

  Guarantees:
  - Registration collapses email/username uniqueness conflicts into `:register_failed`
    and sends a verification email on success.
  - Login runs constant-time dummy verification (`Password.no_user_verify/0`) on blank
    identifiers or missing users.
  - `accept_tos/3` atomically locks the user row, revokes the presented `jti`, records
    consent to `Auth.Tos.current_version/0`, and issues a capped replacement token.

  Non-guarantees: HTTP rate limiting or JWT cookie/header extraction (handled by
  `AuthWeb`).

  Submodules:
  - `Auth.Accounts.Sessions` — access/refresh session issuance, rotation, family reuse revoke, logout
  - `Auth.Accounts.Recovery` — email verification, password reset/change, account deactivation
  """

  alias Auth.Accounts.{Recovery, Sessions, TokenRevocation, User}
  alias Auth.{Password, Repo}

  require Ash.Query
  import Ash.Expr

  @invalid_credentials_message "Invalid username/email or password"
  @generic_register_failure "could not create account"
  @verification_sent_message "If an account exists for that email, a verification message has been sent"
  @password_reset_sent_message "If an account exists for that email, password reset instructions have been sent"

  @typedoc """
  Session payload returned to clients after register/login/refresh.
  `:refresh_token` is only present when Remember Me is enabled.
  """
  @type session :: %{
          required(:access_token) => String.t(),
          required(:token_type) => String.t(),
          required(:expires_in) => non_neg_integer(),
          required(:user) => map(),
          optional(:refresh_token) => String.t()
        }

  @doc "Register a new user account and deliver an email verification token."
  @spec register(map()) :: {:ok, User.t()} | {:error, Ash.Error.t()} | {:error, :register_failed}
  def register(attrs) when is_map(attrs) do
    case User.register(attrs) do
      {:ok, user} = ok ->
        _ = Recovery.deliver_verification_email(user)
        ok

      {:error, %Ash.Error.Invalid{} = error} ->
        if uniqueness_conflict?(error) do
          {:error, :register_failed}
        else
          {:error, error}
        end

      other ->
        other
    end
  end

  @doc """
  Logs in with a username or email. Identifiers containing `@` are treated
  as emails, otherwise as usernames (usernames cannot contain `@`).
  """
  @spec login(String.t(), String.t(), boolean()) ::
          {:ok, session()} | {:error, :invalid_credentials} | {:error, Ash.Error.t()}
  def login(identifier, password, remember_me? \\ false)
      when is_binary(identifier) and is_binary(password) do
    # Ash :ci_string (trim?: true, allow_empty?: false) turns blank/whitespace into
    # Required → Ash.Error.Invalid (not NotFound); treat as auth failure.
    if String.trim(identifier) == "" do
      Password.no_user_verify()
      {:error, :invalid_credentials}
    else
      case get_by_identifier(identifier) do
        {:ok, user} ->
          pw_verified = Password.verify(password, user.password_hash)

          if pw_verified and user.status == :active do
            case issue_session(user, remember_me?) do
              {:ok, session} -> {:ok, session}
              _ -> {:error, :invalid_credentials}
            end
          else
            {:error, :invalid_credentials}
          end

        {:error, error} ->
          if Auth.AshErrors.not_found?(error) do
            Password.no_user_verify()
            {:error, :invalid_credentials}
          else
            {:error, error}
          end
      end
    end
  end

  @doc """
  x014a: records consent to the Terms version the user was shown and issues a new access token.

  `presented_version` must equal the currently published version
  (`Auth.Tos.current_version/0`). If it does not (the Terms changed after the client displayed
  them) the consent history is **not** touched and `{:error, {:stale_tos_version, info}}` carries
  the latest version + its version-fixed URL so the client can re-present it. Consent is never
  recorded against a version other than the presented one.

  The returned session has no refresh token: the caller's existing refresh token stays valid
  and its next rotation mints a JWT carrying the updated `tos_version`.

  `presented_claims` are the verified claims of the access token that called the API. Re-consent
  is a **swap, not a renewal**: the returned token never outlives the presented one (`exp` is
  capped, `{:error, :token_expired}` once it is reached) and the presented `jti` is revoked, so
  it cannot extend a session, fork it into parallel tokens, or bypass refresh rotation /
  revocation. A user who already agreed to this version is not written again (idempotent retry).
  Claims without an integer `exp` / binary `jti`, or a user that is no longer `:active`, are refused
  (`{:error, :invalid_token_claims}`); an already revoked `jti` gives `{:error, :revoked}`. The
  whole swap (user row lock, revoke, consent, signing) is one transaction: on any error nothing
  is recorded.

  Non-guarantee: previously issued access tokens keep their old `tos_version` claim until they
  expire (world keeps refusing them; the client swaps in the returned token).
  """
  @spec accept_tos(User.t(), term(), map()) ::
          {:ok, session()}
          | {:error, {:stale_tos_version, Auth.Tos.info()}}
          | {:error, :token_expired | :invalid_token_claims | :revoked}
          | {:error, Ash.Error.t()}
          | {:error, any()}
  def accept_tos(%User{} = user, presented_version, %{"exp" => exp, "jti" => jti})
      when is_integer(exp) and is_binary(jti) do
    if presented_version == Auth.Tos.current_version() do
      swap_tos_session(user.id, presented_version, exp, jti)
    else
      {:error, {:stale_tos_version, Auth.Tos.info()}}
    end
  end

  def accept_tos(%User{}, _presented_version, _claims), do: {:error, :invalid_token_claims}

  @doc "Fetch a user by UUID, raising if not found."
  @spec get_user!(Ecto.UUID.t()) :: User.t()
  def get_user!(id), do: Ash.get!(User, id)

  @doc "Build the client-facing user summary map included in session responses."
  @spec user_payload(User.t()) :: map()
  def user_payload(%User{} = user) do
    %{
      user_id: user.id,
      username: to_string(user.username),
      email: to_string(user.email),
      email_verified: not is_nil(user.email_verified_at)
    }
  end

  @doc "Generic registration failure message (avoids account enumeration)."
  @spec generic_register_failure() :: String.t()
  def generic_register_failure, do: @generic_register_failure

  @doc "Generic verification-sent message (avoids account enumeration)."
  @spec verification_sent_message() :: String.t()
  def verification_sent_message, do: @verification_sent_message

  @doc "Generic password-reset-sent message (avoids account enumeration)."
  @spec password_reset_sent_message() :: String.t()
  def password_reset_sent_message, do: @password_reset_sent_message

  @doc "Generic invalid credentials message."
  @spec invalid_credentials_message() :: String.t()
  def invalid_credentials_message, do: @invalid_credentials_message

  # ── Sessions (`Auth.Accounts.Sessions`) ──────────────────────────────────────

  @doc "See `Auth.Accounts.Sessions.issue_session/3`."
  @spec issue_session(User.t(), boolean(), keyword()) :: {:ok, session()} | {:error, any()}
  defdelegate issue_session(user, remember_me?, token_opts \\ []), to: Sessions

  @doc "See `Auth.Accounts.Sessions.refresh/1`."
  @spec refresh(String.t()) :: {:ok, session()} | {:error, :invalid_refresh_token}
  defdelegate refresh(refresh_token), to: Sessions

  @doc "See `Auth.Accounts.Sessions.logout/4`."
  @spec logout(String.t(), String.t(), DateTime.t(), String.t() | nil) ::
          {:ok, TokenRevocation.t()} | {:error, Ash.Error.t()}
  defdelegate logout(jti, user_id, expires_at, refresh_token \\ nil), to: Sessions

  # ── Recovery & lifecycle (`Auth.Accounts.Recovery`) ──────────────────────────

  @doc "See `Auth.Accounts.Recovery.verify_email/1`."
  @spec verify_email(String.t()) :: :ok | {:error, :invalid_token}
  defdelegate verify_email(token), to: Recovery

  @doc "See `Auth.Accounts.Recovery.resend_verification_email/1`."
  @spec resend_verification_email(String.t()) :: :ok
  defdelegate resend_verification_email(email), to: Recovery

  @doc "See `Auth.Accounts.Recovery.request_password_reset/1`."
  @spec request_password_reset(String.t()) :: :ok
  defdelegate request_password_reset(email), to: Recovery

  @doc "See `Auth.Accounts.Recovery.reset_password/2`."
  @spec reset_password(String.t(), String.t()) ::
          :ok | {:error, :invalid_token} | {:error, Ash.Error.t()}
  defdelegate reset_password(token, password), to: Recovery

  @doc "See `Auth.Accounts.Recovery.change_password/3`."
  @spec change_password(User.t(), String.t(), String.t()) ::
          :ok | {:error, :invalid_credentials} | {:error, Ash.Error.t()}
  defdelegate change_password(user, current_password, new_password), to: Recovery

  @doc "See `Auth.Accounts.Recovery.deactivate_account/4`."
  @spec deactivate_account(User.t(), String.t(), DateTime.t(), String.t() | nil) ::
          :ok | {:error, Ash.Error.t()}
  defdelegate deactivate_account(user, jti, expires_at, refresh_token \\ nil), to: Recovery

  @doc false
  @spec create_account_token_for_test(User.t(), :email_verification | :password_reset, keyword()) ::
          {:ok, String.t()} | {:error, term()}
  defdelegate create_account_token_for_test(user, purpose, opts \\ []), to: Recovery

  # ---------------------------------------------------------------------------
  # Private — login & ToS swap helpers
  # ---------------------------------------------------------------------------

  # One transaction: lock the user row (serializes concurrent swaps by the same account), then
  # revoke the presented jti, record consent and sign the capped token. Any failure rolls the
  # whole thing back, so consent is never recorded without a usable replacement token and one
  # presented jti can never be swapped twice.
  defp swap_tos_session(user_id, version, exp, jti) do
    case Repo.transaction(fn ->
           with {:ok, %User{status: :active} = locked} <- lock_user(user_id),
                :ok <- ensure_jti_not_revoked(jti),
                {:ok, _revoked} <-
                  TokenRevocation.revoke(%{
                    jti: jti,
                    user_id: user_id,
                    expires_at: DateTime.from_unix!(exp)
                  }),
                {:ok, updated} <- record_tos_agreement(locked, version),
                {:ok, session} <- issue_session(updated, false, max_exp: exp) do
             session
           else
             {:error, error} -> Repo.rollback(error)
             _ -> Repo.rollback(:invalid_token_claims)
           end
         end) do
      {:ok, session} -> {:ok, session}
      {:error, error} -> {:error, error}
    end
  end

  defp lock_user(user_id) do
    User
    |> Ash.Query.filter(expr(id == ^user_id))
    |> Ash.Query.lock("FOR UPDATE")
    |> Ash.read_one()
  end

  defp ensure_jti_not_revoked(jti) do
    case TokenRevocation.get_by_jti(jti) do
      {:ok, _} -> {:error, :revoked}
      {:error, error} -> if Auth.AshErrors.not_found?(error), do: :ok, else: {:error, error}
    end
  end

  defp record_tos_agreement(%User{tos_version: version} = user, version) when is_binary(version),
    do: {:ok, user}

  defp record_tos_agreement(%User{} = user, version),
    do: User.accept_tos(user, %{tos_version: version, tos_agreed: true})

  defp get_by_identifier(identifier) do
    if String.contains?(identifier, "@") do
      User.get_by_email(identifier)
    else
      User.get_by_username(identifier)
    end
  end

  defp uniqueness_conflict?(%Ash.Error.Invalid{errors: errors}) when is_list(errors) do
    Enum.any?(errors, &uniqueness_conflict_error?/1)
  end

  defp uniqueness_conflict?(_), do: false

  defp uniqueness_conflict_error?(%Ash.Error.Changes.InvalidAttribute{
         field: field,
         message: message
       })
       when field in [:email, :username] and is_binary(message) do
    String.contains?(String.downcase(message), "already been taken")
  end

  defp uniqueness_conflict_error?(%Ash.Error.Invalid{errors: errors}) when is_list(errors) do
    Enum.any?(errors, &uniqueness_conflict_error?/1)
  end

  defp uniqueness_conflict_error?(_), do: false
end
