defmodule AuthWeb.Plugs.RateLimit do
  @moduledoc """
  Applies per-endpoint rate limits to auth API routes.

  - `login`: IP and identifier
  - `register`: IP and email
  - `refresh`: IP first, then refresh token family (falls back to token hash when unknown)
  - `resend_verification`: IP and email
  - `forgot_password`: IP and email
  - `reset_password`: IP
  - `verify_email`: IP
  - `operator_info`: IP (s-966 public `GET /api/v1/operator`)
  - `social_mutate`: IP and authenticated user (Follow / Friendship mutates · x0043)
  - `social_read`: IP and authenticated user (`POST /api/v1/social/friends/check` · s-1124)

  x010f: credential routes and `social_read` may set optional `:short` on each axis (`%{limit, period_ms}`).
  When present, the short window is consumed before the long window (burst 429).
  """

  import Plug.Conn
  import Phoenix.Controller

  alias Auth.Accounts.RefreshToken
  alias Auth.RateLimit

  def init(opts), do: opts

  def call(conn, _opts) do
    case action_for(conn) do
      nil -> conn
      action -> enforce(conn, action)
    end
  end

  defp enforce(conn, action) do
    limits = limits_for(action)

    case first_exceeded_axis(conn, action, limits) do
      nil ->
        conn

      {_axis, period_ms} ->
        conn
        |> put_resp_header("retry-after", Integer.to_string(retry_after_seconds(period_ms)))
        |> put_status(:too_many_requests)
        |> put_view(AuthWeb.ErrorJSON)
        |> render(:"429")
        |> halt()
    end
  end

  # Refresh is handled here (IP then token), not via `rate_limit_keys/2`.
  defp first_exceeded_axis(conn, :refresh, limits) do
    ip = AuthWeb.ClientIp.from_conn(conn)

    case check_rate_limit(:refresh, :ip, ip, limits) do
      {:rate_limited, period_ms} ->
        {:ip, period_ms}

      :ok ->
        check_refresh_token_limit(conn, limits)
    end
  end

  defp first_exceeded_axis(conn, action, limits) do
    Enum.find_value(rate_limit_keys(conn, action), fn {axis, key} ->
      case check_rate_limit(action, axis, key, limits) do
        {:rate_limited, period_ms} -> {axis, period_ms}
        :ok -> false
      end
    end)
  end

  defp check_refresh_token_limit(conn, limits) do
    case conn.params["refresh_token"] do
      refresh_token when is_binary(refresh_token) and refresh_token != "" ->
        case check_rate_limit(:refresh, :token, token_key(refresh_token), limits) do
          {:rate_limited, period_ms} -> {:token, period_ms}
          :ok -> nil
        end

      _ ->
        nil
    end
  end

  defp check_rate_limit(action, axis, key, limits) do
    limit_config = Map.fetch!(limits, axis)

    case Map.get(limit_config, :short) do
      %{limit: _, period_ms: short_period_ms} = short_cfg ->
        case RateLimit.hit(bucket(action, axis, :short), key, short_cfg) do
          {:error, :rate_limited} ->
            {:rate_limited, short_period_ms}

          :ok ->
            hit_long_window(action, axis, key, limit_config)
        end

      _ ->
        hit_long_window(action, axis, key, limit_config)
    end
  end

  defp hit_long_window(action, axis, key, limit_config) do
    case RateLimit.hit(bucket(action, axis), key, limit_config) do
      :ok -> :ok
      {:error, :rate_limited} -> {:rate_limited, limit_config.period_ms}
    end
  end

  defp action_for(%{path_info: ["api", "v1", "auth", "login"]}), do: :login
  defp action_for(%{path_info: ["api", "v1", "auth", "register"]}), do: :register
  defp action_for(%{path_info: ["api", "v1", "auth", "refresh"]}), do: :refresh

  defp action_for(%{path_info: ["api", "v1", "auth", "verify-email"]}),
    do: :verify_email

  defp action_for(%{path_info: ["api", "v1", "auth", "resend-verification"]}),
    do: :resend_verification

  defp action_for(%{path_info: ["api", "v1", "auth", "forgot-password"]}),
    do: :forgot_password

  defp action_for(%{path_info: ["api", "v1", "auth", "reset-password"]}),
    do: :reset_password

  defp action_for(%{method: "GET", path_info: ["api", "v1", "operator"]}), do: :operator_info

  defp action_for(%{method: "POST", path_info: ["api", "v1", "social", "friends", "check"]}),
    do: :social_read

  defp action_for(%{path_info: ["api", "v1", "social" | _rest]}), do: :social_mutate

  defp action_for(_conn), do: nil

  defp rate_limit_keys(conn, :login) do
    with_ip(conn, fn ip ->
      case conn.params["identifier"] do
        identifier when is_binary(identifier) and identifier != "" ->
          [{:ip, ip}, {:identifier, normalize(identifier)}]

        _ ->
          [{:ip, ip}]
      end
    end)
  end

  defp rate_limit_keys(conn, :register) do
    with_ip(conn, fn ip ->
      case conn.params["email"] do
        email when is_binary(email) and email != "" ->
          [{:ip, ip}, {:email, normalize(email)}]

        _ ->
          [{:ip, ip}]
      end
    end)
  end

  defp rate_limit_keys(conn, :resend_verification) do
    with_ip(conn, fn ip ->
      case conn.params["email"] do
        email when is_binary(email) and email != "" ->
          [{:ip, ip}, {:email, normalize(email)}]

        _ ->
          [{:ip, ip}]
      end
    end)
  end

  defp rate_limit_keys(conn, :forgot_password) do
    with_ip(conn, fn ip ->
      case conn.params["email"] do
        email when is_binary(email) and email != "" ->
          [{:ip, ip}, {:email, normalize(email)}]

        _ ->
          [{:ip, ip}]
      end
    end)
  end

  defp rate_limit_keys(conn, :reset_password) do
    with_ip(conn, fn ip -> [{:ip, ip}] end)
  end

  defp rate_limit_keys(conn, :verify_email) do
    with_ip(conn, fn ip -> [{:ip, ip}] end)
  end

  defp rate_limit_keys(conn, :operator_info) do
    with_ip(conn, fn ip -> [{:ip, ip}] end)
  end

  defp rate_limit_keys(conn, action) when action in [:social_mutate, :social_read] do
    with_ip(conn, fn ip ->
      case conn.assigns[:current_user_id] do
        id when is_binary(id) and id != "" ->
          [{:ip, ip}, {:user, id}]

        _ ->
          [{:ip, ip}]
      end
    end)
  end

  defp with_ip(conn, fun) do
    fun.(AuthWeb.ClientIp.from_conn(conn))
  end

  defp normalize(value) do
    value
    |> String.trim()
    |> String.downcase()
  end

  defp token_key(refresh_token) do
    hash =
      :crypto.hash(:sha256, refresh_token)
      |> Base.encode16(case: :lower)

    case RefreshToken.get_by_token_hash(hash) do
      {:ok, %{family_id: family_id}} -> "family:" <> family_id
      _ -> "token:" <> hash
    end
  end

  defp bucket(:login, :ip), do: :login_ip
  defp bucket(:login, :identifier), do: :login_identifier
  defp bucket(:register, :ip), do: :register_ip
  defp bucket(:register, :email), do: :register_email
  defp bucket(:refresh, :ip), do: :refresh_ip
  defp bucket(:refresh, :token), do: :refresh_token
  defp bucket(:resend_verification, :ip), do: :resend_verification_ip
  defp bucket(:resend_verification, :email), do: :resend_verification_email
  defp bucket(:forgot_password, :ip), do: :forgot_password_ip
  defp bucket(:forgot_password, :email), do: :forgot_password_email
  defp bucket(:reset_password, :ip), do: :reset_password_ip
  defp bucket(:verify_email, :ip), do: :verify_email_ip
  defp bucket(:operator_info, :ip), do: :operator_info_ip
  defp bucket(:social_mutate, :ip), do: :social_mutate_ip
  defp bucket(:social_mutate, :user), do: :social_mutate_user
  defp bucket(:social_read, :ip), do: :social_read_ip
  defp bucket(:social_read, :user), do: :social_read_user

  defp bucket(:login, :ip, :short), do: :login_ip_short
  defp bucket(:login, :identifier, :short), do: :login_identifier_short
  defp bucket(:register, :ip, :short), do: :register_ip_short
  defp bucket(:register, :email, :short), do: :register_email_short
  defp bucket(:refresh, :ip, :short), do: :refresh_ip_short
  defp bucket(:refresh, :token, :short), do: :refresh_token_short
  defp bucket(:resend_verification, :ip, :short), do: :resend_verification_ip_short
  defp bucket(:resend_verification, :email, :short), do: :resend_verification_email_short
  defp bucket(:forgot_password, :ip, :short), do: :forgot_password_ip_short
  defp bucket(:forgot_password, :email, :short), do: :forgot_password_email_short
  defp bucket(:reset_password, :ip, :short), do: :reset_password_ip_short
  defp bucket(:verify_email, :ip, :short), do: :verify_email_ip_short
  defp bucket(:operator_info, :ip, :short), do: :operator_info_ip_short
  defp bucket(:social_read, :ip, :short), do: :social_read_ip_short
  defp bucket(:social_read, :user, :short), do: :social_read_user_short

  defp limits_for(action) do
    Application.get_env(:auth, RateLimit, [])
    |> Keyword.get(:limits, %{})
    |> Map.fetch!(action)
  end

  defp retry_after_seconds(period_ms) do
    now = System.system_time(:millisecond)
    remaining_ms = period_ms - rem(now, period_ms)

    remaining_ms
    |> div(1000)
    |> max(1)
  end
end
