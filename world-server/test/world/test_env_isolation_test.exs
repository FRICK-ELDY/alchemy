defmodule World.TestEnvIsolationTest do
  use ExUnit.Case, async: true

  @moduledoc """
  x003b / #357: `config/runtime.exs` must not let compose / developer `.env`
  (`WORLD_DATABASE_PATH`, `ASSETS_JWKS_URL`) override ExUnit fixtures.

  CI (`ci.sh` / `ci-world-local.sh`) sets non-empty pollution values so these
  tests can prove the live config is not those env values.

  Also pins test settings that other tests rely on, such as the Repo `pool_size` (see the comment
  in `config/test.exs`). Only the configured value is checked, not the behavior.
  """

  test "test database path is the sqlite fixture not compose WORLD_DATABASE_PATH" do
    db = Application.get_env(:world, World.Repo)[:database]
    assert is_binary(db)
    assert String.contains?(db, "world_test")
    assert String.ends_with?(db, ".db")

    case System.get_env("WORLD_DATABASE_PATH") do
      path when is_binary(path) and byte_size(path) > 0 ->
        refute db == path,
               "Repo database must ignore WORLD_DATABASE_PATH=#{inspect(path)} (got #{inspect(db)})"

      _ ->
        # Local `mix test` without pollution env — fixture path alone is the contract.
        :ok
    end
  end

  test "Repo pool_size stays 1 in test (#1196)" do
    assert Application.get_env(:world, World.Repo)[:pool_size] == 1
  end

  test "auth_jwks_fetch_on_start stays false in test" do
    assert Application.get_env(:world, :auth_jwks_fetch_on_start) == false
  end

  test "assets_jwks_url stays test fixture not compose ASSETS_JWKS_URL (#357)" do
    url = Application.get_env(:world, :assets_jwks_url)
    assert url == "http://127.0.0.1:9/.well-known/jwks.json"
    assert Application.get_env(:world, :assets_jwks_fetch_on_start) == false

    case System.get_env("ASSETS_JWKS_URL") do
      path when is_binary(path) and byte_size(path) > 0 ->
        refute url == path,
               "assets_jwks_url must ignore ASSETS_JWKS_URL=#{inspect(path)} (got #{inspect(url)})"

      _ ->
        :ok
    end
  end

  test "auth_access_mode stays :stub in test" do
    assert Application.get_env(:world, :auth_access_mode) == :stub
  end

  test "zenoh_adapter stays LocalStubAdapter in test" do
    assert Application.get_env(:world, :zenoh_adapter) ==
             World.Network.Zenoh.LocalStubAdapter
  end
end
