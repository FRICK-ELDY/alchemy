defmodule Auth.RateLimit do
  @moduledoc """
  Auth-facing wrapper around `AlchemyRateLimit` (x0071 / x010f).

  Keeps the previous `hit/3` / `reset/0` API used by `AuthWeb.Plugs.RateLimit`.
  Short-window buckets (`*_short`) pair with optional `:short` axis config.
  """

  @buckets [
    login_ip: {:login, :ip},
    login_ip_short: {:login, :ip, :short},
    login_identifier: {:login, :identifier},
    login_identifier_short: {:login, :identifier, :short},
    register_ip: {:register, :ip},
    register_ip_short: {:register, :ip, :short},
    register_email: {:register, :email},
    register_email_short: {:register, :email, :short},
    refresh_ip: {:refresh, :ip},
    refresh_ip_short: {:refresh, :ip, :short},
    refresh_token: {:refresh, :token},
    refresh_token_short: {:refresh, :token, :short},
    resend_verification_ip: {:resend_verification, :ip},
    resend_verification_ip_short: {:resend_verification, :ip, :short},
    resend_verification_email: {:resend_verification, :email},
    resend_verification_email_short: {:resend_verification, :email, :short},
    forgot_password_ip: {:forgot_password, :ip},
    forgot_password_ip_short: {:forgot_password, :ip, :short},
    forgot_password_email: {:forgot_password, :email},
    forgot_password_email_short: {:forgot_password, :email, :short},
    reset_password_ip: {:reset_password, :ip},
    reset_password_ip_short: {:reset_password, :ip, :short},
    verify_email_ip: {:verify_email, :ip},
    verify_email_ip_short: {:verify_email, :ip, :short},
    social_mutate_ip: {:social_mutate, :ip},
    social_mutate_user: {:social_mutate, :user},
    social_read_ip: {:social_read, :ip},
    social_read_ip_short: {:social_read, :ip, :short},
    social_read_user: {:social_read, :user},
    social_read_user_short: {:social_read, :user, :short}
  ]

  @type limit_config :: AlchemyRateLimit.limit_config()

  def child_spec(opts) do
    %{
      id: __MODULE__,
      start: {__MODULE__, :start_link, [opts]},
      type: :worker,
      restart: :permanent,
      shutdown: 5000
    }
  end

  def start_link(opts \\ []) do
    AlchemyRateLimit.start_link(
      Keyword.merge(
        [
          name: __MODULE__,
          table: :auth_rate_limit,
          otp_app: :auth,
          config_key: __MODULE__,
          telemetry_prefix: [:auth, :rate_limit],
          log_event: "auth.rate_limit.throttle",
          buckets: @buckets
        ],
        opts
      )
    )
  end

  @spec hit(atom(), String.t(), limit_config()) :: :ok | {:error, :rate_limited}
  def hit(bucket, key, config) do
    AlchemyRateLimit.hit(__MODULE__, bucket, key, config)
  end

  @doc false
  def reset do
    AlchemyRateLimit.reset(__MODULE__)
  end
end
