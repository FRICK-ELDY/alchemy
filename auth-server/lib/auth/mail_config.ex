defmodule Auth.MailConfig do
  @moduledoc """
  Configures `Auth.Mailer` from environment variables at startup (prod).

  Guarantees (SMTP):
  - connects to `SMTP_RELAY_HOST` directly (`no_mx_lookups: true`); does not
    follow MX records for the relay hostname
  - TCP connect uses an explicit `timeout` (5s; same as gen_smtp's connect default)

  Non-guarantees: SMTP dialogue / recv duration (gen_smtp hardcodes a long recv
  timeout); provider reachability; delivery to the recipient mailbox.
  Register/reset API latency is bounded separately via `:mail_async`.
  """

  @providers ~w(postmark sendgrid mailgun smtp)
  # Explicit connect timeout for the relay host (gen_smtp connect default is also 5s).
  @smtp_timeout_ms 5_000

  @spec configure!() :: :ok
  def configure! do
    provider =
      System.get_env("MAIL_PROVIDER", "postmark")
      |> String.downcase()

    if provider not in @providers do
      raise """
      MAIL_PROVIDER must be one of #{inspect(@providers)}, got: #{inspect(provider)}
      """
    end

    mail_from = mail_from!()
    Application.put_env(:auth, :mail_from, mail_from)

    case provider do
      "postmark" -> configure_postmark!(mail_from)
      "sendgrid" -> configure_sendgrid!(mail_from)
      "mailgun" -> configure_mailgun!(mail_from)
      "smtp" -> configure_smtp!(mail_from)
    end

    :ok
  end

  defp mail_from! do
    name = System.get_env("MAIL_FROM_NAME", "Alchemy Auth")
    address = System.get_env("MAIL_FROM_ADDRESS") || raise_missing_env("MAIL_FROM_ADDRESS")
    {name, address}
  end

  defp configure_postmark!(mail_from) do
    api_key = fetch_env!("POSTMARK_API_KEY")

    Application.put_env(:auth, Auth.Mailer,
      adapter: Swoosh.Adapters.Postmark,
      api_key: api_key,
      from: mail_from
    )
  end

  defp configure_sendgrid!(mail_from) do
    api_key = fetch_env!("SENDGRID_API_KEY")

    Application.put_env(:auth, Auth.Mailer,
      adapter: Swoosh.Adapters.Sendgrid,
      api_key: api_key,
      from: mail_from
    )
  end

  defp configure_mailgun!(mail_from) do
    api_key = fetch_env!("MAILGUN_API_KEY")
    domain = fetch_env!("MAILGUN_DOMAIN")

    Application.put_env(:auth, Auth.Mailer,
      adapter: Swoosh.Adapters.Mailgun,
      api_key: api_key,
      domain: domain,
      from: mail_from
    )
  end

  defp configure_smtp!(mail_from) do
    relay = fetch_env!("SMTP_RELAY_HOST")
    port = String.to_integer(System.get_env("SMTP_RELAY_PORT", "587"))
    username = System.get_env("SMTP_USERNAME")
    password = System.get_env("SMTP_PASSWORD")
    tls? = System.get_env("SMTP_TLS") in ~w(true 1)
    ssl? = System.get_env("SMTP_SSL") in ~w(true 1)

    smtp_config =
      [
        adapter: Swoosh.Adapters.SMTP,
        relay: relay,
        port: port,
        ssl: ssl?,
        tls: if(tls?, do: :always, else: :never),
        auth: if(smtp_credentials?(username, password), do: :always, else: :never),
        username: username,
        password: password,
        from: mail_from,
        # Relay host is an SMTP smarthost, not a recipient domain — skip MX (#452).
        no_mx_lookups: true,
        timeout: @smtp_timeout_ms,
        retries: 1
      ]
      |> Enum.reject(fn {_key, value} -> value in [nil, ""] end)

    Application.put_env(:auth, Auth.Mailer, smtp_config)
  end

  defp smtp_credentials?(username, password) do
    present?(username) and present?(password)
  end

  defp present?(value) when is_binary(value) and value != "", do: true
  defp present?(_), do: false

  defp fetch_env!(name) do
    System.get_env(name) || raise_missing_env(name)
  end

  defp raise_missing_env(name) do
    provider = System.get_env("MAIL_PROVIDER", "postmark")

    raise """
    environment variable #{name} is missing.
    For MAIL_PROVIDER=#{provider}, #{name} is required.
    """
  end
end
