defmodule Auth.RevocationFaults do
  @moduledoc """
  Makes token revocation fail at the database, so the production code needs no switch that
  could disable it.

  The DDL runs inside the test's sandbox transaction and is rolled back with it. It locks the
  table until then: use only from `async: false` tests.
  """

  alias Auth.Repo

  @doc "Every refresh token update fails; the DB error message carries the row's `token_hash`."
  def fail_refresh_token_updates! do
    fail!("refresh_tokens", "UPDATE", "OLD.token_hash")
  end

  @doc "Every access token revocation fails; the DB error message carries the `jti`."
  def fail_access_token_revocations! do
    fail!("token_revocations", "INSERT", "NEW.jti")
  end

  @doc "Every refresh token lookup by hash fails with a DB error (not NotFound)."
  def fail_refresh_token_lookups! do
    Repo.query!("ALTER TABLE refresh_tokens RENAME COLUMN token_hash TO token_hash_off")
    :ok
  end

  defp fail!(table, operation, leaked_value) do
    Repo.query!("""
    CREATE FUNCTION fail_#{table}() RETURNS trigger LANGUAGE plpgsql AS $$
    BEGIN
      RAISE EXCEPTION 'injected failure for %', #{leaked_value};
    END
    $$
    """)

    Repo.query!("""
    CREATE TRIGGER fail_#{table} BEFORE #{operation} ON #{table}
    FOR EACH ROW EXECUTE FUNCTION fail_#{table}()
    """)

    :ok
  end
end
