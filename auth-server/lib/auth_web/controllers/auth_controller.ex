defmodule AuthWeb.AuthController do
  use AuthWeb, :controller

  require Logger

  alias Auth.Accounts

  @register_required ~w(username email password birthday tos_agreed)

  def register(conn, params) do
    missing = Enum.filter(@register_required, &blank?(params[&1]))

    if missing == [] do
      do_register(conn, params)
    else
      conn
      |> put_status(:unprocessable_entity)
      |> json(%{
        errors: %{
          detail: "#{Enum.join(missing, ", ")} required",
          fields: Map.new(missing, &{&1, ["is required"]})
        }
      })
    end
  end

  defp do_register(conn, params) do
    attrs = %{
      username: params["username"],
      email: params["email"],
      password: params["password"],
      birthday: params["birthday"],
      promo_code: presence(params["promo_code"]),
      tos_agreed: params["tos_agreed"]
    }

    with {:ok, user} <- Accounts.register(attrs),
         {:ok, session} <- Accounts.issue_session(user, params["remember_me"] == true) do
      conn
      |> put_status(:created)
      |> json(session)
    else
      {:error, :register_failed} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: %{detail: Accounts.generic_register_failure()}})

      {:error, %Ash.Error.Invalid{} = error} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: register_errors(error)})

      {:error, other} ->
        Logger.error("registration failed unexpectedly: #{inspect(other)}")

        conn
        |> put_status(:internal_server_error)
        |> json(%{errors: %{detail: "An unexpected error occurred"}})
    end
  end

  def login(conn, %{"identifier" => identifier, "password" => password} = params)
      when is_binary(identifier) and is_binary(password) do
    case Accounts.login(identifier, password, params["remember_me"] == true) do
      {:ok, session} ->
        Auth.Metrics.inc(:login_total)
        json(conn, session)

      {:error, :invalid_credentials} ->
        Auth.Metrics.inc(:login_errors_total)

        conn
        |> put_status(:unauthorized)
        |> json(%{errors: %{detail: Accounts.invalid_credentials_message()}})

      {:error, other} ->
        Auth.Metrics.inc(:login_errors_total)
        Logger.error("login failed unexpectedly: #{inspect(other)}")

        conn
        |> put_status(:internal_server_error)
        |> json(%{errors: %{detail: "An unexpected error occurred"}})
    end
  end

  def login(conn, _params) do
    # Malformed body — not counted as login_errors_total (auth failure metric).
    conn
    |> put_status(:unauthorized)
    |> json(%{errors: %{detail: Accounts.invalid_credentials_message()}})
  end

  def refresh(conn, %{"refresh_token" => refresh_token}) when is_binary(refresh_token) do
    case Accounts.refresh(refresh_token) do
      {:ok, session} ->
        json(conn, session)

      {:error, :invalid_refresh_token} ->
        conn
        |> put_status(:unauthorized)
        |> json(%{errors: %{detail: "Invalid or expired refresh token"}})
    end
  end

  def refresh(conn, _params) do
    conn
    |> put_status(:unauthorized)
    |> json(%{errors: %{detail: "Invalid or expired refresh token"}})
  end

  def logout(conn, params) do
    claims = conn.assigns.token_claims
    expires_at = DateTime.from_unix!(claims["exp"])
    refresh_token = presence(params["refresh_token"])

    case Accounts.logout(claims["jti"], claims["sub"], expires_at, refresh_token) do
      {:ok, _} ->
        send_resp(conn, :no_content, "")

      {:error, _error} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: %{detail: "could not revoke token"}})
    end
  end

  def me(conn, _params) do
    user = conn.assigns.current_user

    payload = %{
      user_id: user.id,
      username: to_string(user.username),
      email: to_string(user.email),
      status: to_string(user.status),
      email_verified: not is_nil(user.email_verified_at)
    }

    payload =
      case Auth.Operator.info() do
        nil -> payload
        operator -> Map.put(payload, :operator, operator)
      end

    json(conn, payload)
  end

  @doc """
  x014a: currently published Terms version + its version-fixed URL (no secrets).
  Lets a client show the Terms before it asks the user to agree.
  """
  def show_tos(conn, _params) do
    json(conn, Auth.Tos.info())
  end

  @doc """
  x014a: re-consent. Body `%{"tos_version" => shown_version, "tos_agreed" => true}`.

  `200` + session (access token with the updated `tos_version`) when `tos_version` is the
  published version; `409` + latest version/URL (consent history untouched) when it is not;
  `422` when consent is not an explicit `true` or the version is missing.
  """
  def accept_tos(conn, %{"tos_version" => version, "tos_agreed" => true})
      when is_binary(version) and version != "" do
    user = conn.assigns.current_user

    # Swap, not renewal: the new token is capped at the presented one's `exp` and the presented
    # `jti` is revoked (see `Accounts.accept_tos/3`).
    case Accounts.accept_tos(user, version, conn.assigns.token_claims) do
      {:ok, session} ->
        json(conn, session)

      {:error, reason} when reason in [:token_expired, :invalid_token_claims, :revoked] ->
        conn
        |> put_status(:unauthorized)
        |> json(%{errors: %{detail: "Access token cannot be exchanged"}})

      {:error, {:stale_tos_version, info}} ->
        stale_tos_response(conn, info)

      {:error, %Ash.Error.Invalid{} = error} ->
        # Defense in depth: if the action-level guard (`CurrentTosVersion`) ever rejects a stale
        # version past the check above, answer it like that check (409), not as a 422.
        if stale_tos_argument?(error) do
          stale_tos_response(conn, Auth.Tos.info())
        else
          conn
          |> put_status(:unprocessable_entity)
          |> json(%{errors: register_errors(error)})
        end

      {:error, other} ->
        Logger.error("accept_tos failed unexpectedly: #{inspect(other)}")

        conn
        |> put_status(:internal_server_error)
        |> json(%{errors: %{detail: "An unexpected error occurred"}})
    end
  end

  def accept_tos(conn, _params) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{
      errors: %{
        detail: "tos_version and tos_agreed=true are required",
        fields: %{
          "tos_version" => ["is required"],
          "tos_agreed" => ["must be accepted"]
        }
      }
    })
  end

  defp stale_tos_response(conn, info) do
    conn
    |> put_status(:conflict)
    |> json(
      Map.put(info, :errors, %{
        detail: "Terms of Service version is out of date",
        code: "tos_version_stale"
      })
    )
  end

  defp stale_tos_argument?(%Ash.Error.Invalid{errors: errors}) do
    Enum.any?(errors, &match?(%Ash.Error.Changes.InvalidArgument{field: :tos_version}, &1))
  end

  def verify_email(conn, %{"token" => token}) when is_binary(token) do
    case Accounts.verify_email(token) do
      :ok ->
        send_resp(conn, :no_content, "")

      {:error, :invalid_token} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: %{detail: "Invalid or expired verification token"}})
    end
  end

  def verify_email(conn, _params) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{errors: %{detail: "Invalid or expired verification token"}})
  end

  def resend_verification(conn, %{"email" => email}) when is_binary(email) do
    :ok = Accounts.resend_verification_email(email)

    json(conn, %{message: Accounts.verification_sent_message()})
  end

  def resend_verification(conn, _params) do
    json(conn, %{message: Accounts.verification_sent_message()})
  end

  def forgot_password(conn, %{"email" => email}) when is_binary(email) do
    :ok = Accounts.request_password_reset(email)

    json(conn, %{message: Accounts.password_reset_sent_message()})
  end

  def forgot_password(conn, _params) do
    json(conn, %{message: Accounts.password_reset_sent_message()})
  end

  def reset_password(conn, %{"token" => token, "password" => password})
      when is_binary(token) and is_binary(password) do
    case Accounts.reset_password(token, password) do
      :ok ->
        send_resp(conn, :no_content, "")

      {:error, :invalid_token} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: %{detail: "Invalid or expired reset token"}})

      {:error, %Ash.Error.Invalid{} = error} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: register_errors(error)})
    end
  end

  def reset_password(conn, _params) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{errors: %{detail: "Invalid or expired reset token"}})
  end

  def change_password(conn, %{"current_password" => current, "new_password" => new})
      when is_binary(current) and is_binary(new) do
    user = conn.assigns.current_user

    case Accounts.change_password(user, current, new) do
      :ok ->
        send_resp(conn, :no_content, "")

      {:error, :invalid_credentials} ->
        conn
        |> put_status(:unauthorized)
        |> json(%{errors: %{detail: Accounts.invalid_credentials_message()}})

      {:error, %Ash.Error.Invalid{} = error} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: register_errors(error)})

      {:error, other} ->
        # Class of the reason only: a failed refresh token revocation can carry token hashes.
        Logger.error("change_password failed reason=#{Auth.AshErrors.reason(other)}")

        conn
        |> put_status(:internal_server_error)
        |> json(%{errors: %{detail: "An unexpected error occurred"}})
    end
  end

  def change_password(conn, _params) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{errors: %{detail: "current_password and new_password are required"}})
  end

  def deactivate(conn, params) do
    user = conn.assigns.current_user
    claims = conn.assigns.token_claims
    expires_at = DateTime.from_unix!(claims["exp"])
    refresh_token = presence(params["refresh_token"])

    case Accounts.deactivate_account(user, claims["jti"], expires_at, refresh_token) do
      :ok ->
        send_resp(conn, :no_content, "")

      {:error, _error} ->
        conn
        |> put_status(:unprocessable_entity)
        |> json(%{errors: %{detail: "could not deactivate account"}})
    end
  end

  defp blank?(nil), do: true
  defp blank?(""), do: true
  defp blank?(_), do: false

  defp presence(value), do: if(blank?(value), do: nil, else: value)

  defp register_errors(%Ash.Error.Invalid{} = error) do
    fields = collect_field_errors(error.errors, %{})

    detail =
      if map_size(fields) == 0 do
        "could not create user"
      else
        "validation failed"
      end

    %{detail: detail, fields: fields}
  end

  defp collect_field_errors(errors, acc) when is_list(errors) do
    Enum.reduce(errors, acc, &collect_field_error/2)
  end

  defp collect_field_error(%Ash.Error.Changes.InvalidAttribute{field: field} = e, acc)
       when not is_nil(field) do
    put_field_error(acc, field, e.message)
  end

  defp collect_field_error(%Ash.Error.Changes.InvalidArgument{field: field} = e, acc)
       when not is_nil(field) do
    put_field_error(acc, field, e.message)
  end

  defp collect_field_error(%Ash.Error.Changes.Required{field: field}, acc)
       when not is_nil(field) do
    put_field_error(acc, field, "is required")
  end

  defp collect_field_error(%Ash.Error.Changes.InvalidChanges{fields: [field | _]} = e, acc)
       when not is_nil(field) do
    put_field_error(acc, field, e.message)
  end

  defp collect_field_error(error, acc) when is_struct(error) do
    case Map.get(error, :errors) do
      nested when is_list(nested) -> collect_field_errors(nested, acc)
      _ -> acc
    end
  end

  defp collect_field_error(_error, acc), do: acc

  defp put_field_error(acc, field, message) do
    message = message || "is invalid"
    Map.update(acc, to_string(field), [message], &(&1 ++ [message]))
  end
end
