defmodule Auth.AccountsRevocationFailureTest do
  @moduledoc """
  s-1189: a failed token revocation is logged and never reported as success.
  """

  # `async: false`: the injected faults are DDL (see `Auth.RevocationFaults`).
  use Auth.DataCase, async: false

  import Auth.AccountsFixtures
  import Auth.RevocationFaults
  import ExUnit.CaptureLog

  alias Auth.Accounts
  alias Auth.Accounts.{RefreshToken, Sessions, TokenRevocation, User}

  setup do
    user = user_fixture()
    {:ok, session} = Accounts.issue_session(user, true)

    %{
      user: user,
      refresh_token: session.refresh_token,
      access_token: session.access_token,
      jti: Ecto.UUID.generate(),
      expires_at: DateTime.add(DateTime.utc_now(), 900, :second)
    }
  end

  describe "refresh/1 family revocation" do
    setup %{refresh_token: reused} do
      {:ok, %{refresh_token: current}} = Accounts.refresh(reused)
      record = record!(reused)
      past_grace = DateTime.utc_now() |> DateTime.add(-30, :second) |> DateTime.truncate(:second)

      {1, _} =
        from(r in RefreshToken, where: r.id == ^record.id)
        |> Repo.update_all(set: [revoked_at: past_grace])

      %{reused: reused, current: current, family_id: record.family_id}
    end

    test "failure is logged and the answer stays invalid_refresh_token", ctx do
      fail_refresh_token_updates!()

      log =
        capture_log(fn ->
          assert {:error, :invalid_refresh_token} = Accounts.refresh(ctx.reused)
        end)

      assert log =~ "[error]"
      assert log =~ "family_id=#{ctx.family_id} revocation failed reason=Postgrex.Error(P0001)"
      refute_secrets(log, [ctx.reused, ctx.current])
      assert is_nil(record!(ctx.current).revoked_at)
    end

    test "a family with nothing left to revoke is a success", ctx do
      assert {:error, :invalid_refresh_token} = Accounts.refresh(ctx.reused)
      assert record!(ctx.current).revoked_at

      log =
        capture_log(fn ->
          assert {:error, :invalid_refresh_token} = Accounts.refresh(ctx.reused)
        end)

      refute log =~ "revocation failed"
    end
  end

  describe "logout/4" do
    test "still revokes the access token when the refresh token cannot be revoked", ctx do
      fail_refresh_token_updates!()

      log = capture_log(fn -> assert {:error, _} = logout(ctx, ctx.refresh_token) end)

      assert log =~ "[error]"
      assert log =~ "logout: refresh token revocation failed reason=Postgrex.Error("
      refute log =~ "access token revocation failed"
      refute_secrets(log, [ctx.refresh_token, ctx.access_token])

      assert {:ok, _} = TokenRevocation.get_by_jti(ctx.jti)
      assert is_nil(record!(ctx.refresh_token).revoked_at)
    end

    test "a lookup error other than NotFound is a failure", ctx do
      fail_refresh_token_lookups!()

      log = capture_log(fn -> assert {:error, _} = logout(ctx, ctx.refresh_token) end)

      assert log =~ "logout: refresh token revocation failed reason=Postgrex.Error("
      refute_secrets(log, [ctx.refresh_token, ctx.access_token])
      assert {:ok, _} = TokenRevocation.get_by_jti(ctx.jti)
    end

    test "fails when only the access token cannot be revoked", ctx do
      fail_access_token_revocations!()

      log = capture_log(fn -> assert {:error, _} = logout(ctx, ctx.refresh_token) end)

      assert log =~ "logout: access token revocation failed reason=Postgrex.Error("
      refute log =~ "refresh token revocation failed"
      assert record!(ctx.refresh_token).revoked_at
    end

    test "attempts and reports both when the database is unreachable", ctx do
      # Without a sandbox connection every query fails (some raise, some return an error).
      Ecto.Adapters.SQL.Sandbox.mode(Repo, :manual)

      log = capture_log(fn -> assert {:error, _} = logout(ctx, ctx.refresh_token) end)

      assert log =~ "logout: refresh token revocation failed reason="
      assert log =~ "logout: access token revocation failed reason="
      refute_secrets(log, [ctx.refresh_token, ctx.access_token])
    end

    test "succeeds when there is no refresh token to revoke", ctx do
      other = user_fixture()
      {:ok, %{refresh_token: others_token}} = Accounts.issue_session(other, true)

      log =
        capture_log(fn ->
          assert {:ok, _} = logout(ctx, nil)
          assert {:ok, _} = logout(new_jti(ctx), "unknown-token")
          assert {:ok, _} = logout(new_jti(ctx), others_token)
          assert {:ok, _} = logout(new_jti(ctx), ctx.refresh_token)
          # Already revoked by the previous call.
          assert {:ok, _} = logout(new_jti(ctx), ctx.refresh_token)
          # The access token is already revoked too, as after a concurrent logout.
          assert {:ok, %{jti: jti}} = logout(ctx, nil)
          assert jti == ctx.jti
        end)

      refute log =~ "revocation failed"
      assert is_nil(record!(others_token).revoked_at)
    end

    test "succeeds when the refresh token is revoked between lookup and update", ctx do
      # The lookup sees an unrevoked row, but the conditional update matches none, as when a
      # concurrent logout commits in between.
      Repo.query!("""
      CREATE FUNCTION skip_refresh_tokens() RETURNS trigger LANGUAGE plpgsql AS $$
      BEGIN
        RETURN NULL;
      END
      $$
      """)

      Repo.query!("""
      CREATE TRIGGER skip_refresh_tokens BEFORE UPDATE ON refresh_tokens
      FOR EACH ROW EXECUTE FUNCTION skip_refresh_tokens()
      """)

      log = capture_log(fn -> assert {:ok, _} = logout(ctx, ctx.refresh_token) end)
      refute log =~ "revocation failed"
    end
  end

  describe "deactivate_account/4" do
    test "is rolled back when refresh tokens cannot be revoked", ctx do
      fail_refresh_token_updates!()

      log = capture_log(fn -> assert {:error, _} = deactivate(ctx) end)

      assert log =~ "account deactivation rolled back reason=Postgrex.Error("
      refute_secrets(log, [ctx.refresh_token, ctx.access_token])
      assert_not_deactivated(ctx)
    end

    test "is rolled back when the access token cannot be revoked", ctx do
      fail_access_token_revocations!()

      log = capture_log(fn -> assert {:error, _} = deactivate(ctx) end)

      assert log =~ "account deactivation rolled back reason=Postgrex.Error("
      refute_secrets(log, [ctx.refresh_token, ctx.access_token])
      assert_not_deactivated(ctx)
    end
  end

  test "reset_password/2 is rolled back and logged when refresh tokens cannot be revoked", ctx do
    token = account_token_fixture(ctx.user, :password_reset)
    fail_refresh_token_updates!()

    log =
      capture_log(fn ->
        assert {:error, :invalid_token} = Accounts.reset_password(token, "Newpassword1")
      end)

    assert log =~ "password reset rolled back reason=Postgrex.Error("
    refute_secrets(log, [ctx.refresh_token, token])
    assert {:ok, _} = Accounts.login(to_string(ctx.user.email), default_password())
  end

  describe "Auth.AshErrors.reason/1" do
    test "names the kind of failure and never its message" do
      hash = Sessions.hash_token("dummy")

      unknown = fn message -> Ash.Error.Unknown.UnknownError.exception(error: message) end

      assert Auth.AshErrors.reason(unknown.("** (Postgrex.Error) ERROR 23505 (x) #{hash}")) ==
               "Postgrex.Error(23505)"

      assert Auth.AshErrors.reason(unknown.("** (RuntimeError) #{hash}")) == "RuntimeError"
      assert Auth.AshErrors.reason(unknown.(hash)) == "Ash.Error.Unknown.UnknownError"
      assert Auth.AshErrors.reason([%RuntimeError{message: hash}]) == "RuntimeError"
      assert Auth.AshErrors.reason(:exit) == ":exit"
      assert Auth.AshErrors.reason(nil) == "unclassified"
      assert Auth.AshErrors.reason(hash) == "unclassified"
    end
  end

  defp logout(ctx, refresh_token) do
    Accounts.logout(ctx.jti, ctx.user.id, ctx.expires_at, refresh_token)
  end

  defp deactivate(ctx) do
    Accounts.deactivate_account(ctx.user, ctx.jti, ctx.expires_at, ctx.refresh_token)
  end

  defp new_jti(ctx), do: %{ctx | jti: Ecto.UUID.generate()}

  defp record!(refresh_token) do
    {:ok, record} = RefreshToken.get_by_token_hash(Sessions.hash_token(refresh_token))
    record
  end

  defp assert_not_deactivated(ctx) do
    assert Ash.get!(User, ctx.user.id).status == :active
    assert is_nil(record!(ctx.refresh_token).revoked_at)
    assert {:error, _} = TokenRevocation.get_by_jti(ctx.jti)
  end

  defp refute_secrets(log, tokens) do
    for token <- tokens do
      refute log =~ token
      refute log =~ Sessions.hash_token(token)
    end
  end
end
