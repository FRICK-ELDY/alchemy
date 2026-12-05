defmodule Auth.Accounts.UserNotifier do
  @moduledoc """
  Delivers account lifecycle emails through `Auth.Mailer`.

  Guarantees:
  - when `:mail_async` is true (default outside test), delivery is scheduled on
    `Auth.TaskSupervisor` and the caller returns without waiting on SMTP/HTTP
  - when `:mail_async` is false (test), delivery is synchronous for assertions

  Non-guarantees: eventual delivery success; async failures are logged only.
  """

  require Logger

  alias Auth.Accounts.{User, UserEmail}
  alias Auth.Mailer

  @spec deliver_verification_email(User.t(), String.t()) :: :ok | {:error, term()}
  def deliver_verification_email(%User{} = user, token) when is_binary(token) do
    deliver(UserEmail.verification_email(user, token))
  end

  @spec deliver_password_reset_email(User.t(), String.t()) :: :ok | {:error, term()}
  def deliver_password_reset_email(%User{} = user, token) when is_binary(token) do
    deliver(UserEmail.password_reset_email(user, token))
  end

  defp deliver(email) do
    if async_delivery?() do
      # Preserve $callers so Swoosh.Adapters.Test (and SQL sandbox allows) still
      # attribute delivery to the originating request/test process.
      callers = [self() | List.wrap(Process.get(:"$callers"))]

      case Task.Supervisor.start_child(Auth.TaskSupervisor, fn ->
             Process.put(:"$callers", callers)
             deliver_now(email)
           end) do
        {:ok, _pid} ->
          :ok

        {:ok, _pid, _info} ->
          :ok

        {:error, reason} = error ->
          Logger.error("failed to schedule email delivery: #{inspect(reason)}")
          error
      end
    else
      deliver_now(email)
    end
  end

  defp deliver_now(email) do
    case Mailer.deliver(email) do
      {:ok, _response} ->
        :ok

      {:error, reason} = error ->
        Logger.error("failed to deliver email: #{inspect(reason)}")
        error
    end
  end

  defp async_delivery? do
    Application.get_env(:auth, :mail_async, true)
  end
end
