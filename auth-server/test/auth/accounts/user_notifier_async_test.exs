defmodule Auth.Accounts.UserNotifierAsyncTest do
  # Mutates `:mail_async` Application env — must not run parallel with sync mail tests.
  use Auth.DataCase, async: false

  alias Auth.Accounts.{User, UserNotifier}

  setup do
    previous = Application.get_env(:auth, :mail_async)
    Application.put_env(:auth, :mail_async, true)

    on_exit(fn ->
      if is_nil(previous) do
        Application.delete_env(:auth, :mail_async)
      else
        Application.put_env(:auth, :mail_async, previous)
      end
    end)

    :ok
  end

  test "deliver_verification_email/2 schedules delivery when mail_async" do
    user = %User{
      id: Ecto.UUID.generate(),
      username: "mailuser",
      email: "async@example.com"
    }

    assert :ok = UserNotifier.deliver_verification_email(user, "async-token")

    assert_receive {:email, email}, 1_000
    assert email.to == [{"", "async@example.com"}]
    assert email.text_body =~ "async-token"
  end
end
