defmodule Auth.MailConfigTest do
  use ExUnit.Case, async: false

  @moduledoc false

  # Guarantees: SMTP mailer config skips MX and sets a finite timeout (#452).
  # Non-guarantees: live SMTP reachability.

  @env_keys ~w(
    MAIL_PROVIDER MAIL_FROM_ADDRESS MAIL_FROM_NAME
    SMTP_RELAY_HOST SMTP_RELAY_PORT SMTP_USERNAME SMTP_PASSWORD SMTP_TLS SMTP_SSL
  )

  setup do
    previous_env =
      Map.new(@env_keys, fn key ->
        {key, System.get_env(key)}
      end)

    previous_mailer = Application.get_env(:auth, Auth.Mailer)
    previous_mail_from = Application.get_env(:auth, :mail_from)

    on_exit(fn ->
      Enum.each(previous_env, fn
        {key, nil} -> System.delete_env(key)
        {key, value} -> System.put_env(key, value)
      end)

      if previous_mailer do
        Application.put_env(:auth, Auth.Mailer, previous_mailer)
      else
        Application.delete_env(:auth, Auth.Mailer)
      end

      if previous_mail_from do
        Application.put_env(:auth, :mail_from, previous_mail_from)
      else
        Application.delete_env(:auth, :mail_from)
      end
    end)

    :ok
  end

  test "configure! smtp sets no_mx_lookups and timeout" do
    System.put_env("MAIL_PROVIDER", "smtp")
    System.put_env("MAIL_FROM_ADDRESS", "noreply@example.com")
    System.put_env("SMTP_RELAY_HOST", "smtp.example.com")
    System.put_env("SMTP_RELAY_PORT", "587")
    System.delete_env("SMTP_USERNAME")
    System.delete_env("SMTP_PASSWORD")
    System.delete_env("SMTP_TLS")
    System.delete_env("SMTP_SSL")

    assert :ok = Auth.MailConfig.configure!()

    mailer = Application.get_env(:auth, Auth.Mailer)
    assert mailer[:adapter] == Swoosh.Adapters.SMTP
    assert mailer[:relay] == "smtp.example.com"
    assert mailer[:no_mx_lookups] == true
    assert mailer[:timeout] == 5_000
    assert mailer[:retries] == 1
  end
end
