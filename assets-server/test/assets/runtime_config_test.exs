defmodule Assets.RuntimeConfigTest do
  use ExUnit.Case, async: false

  @env_keys ~w(AUTH_JWT_ISSUER AUTH_JWT_AUDIENCE)

  setup do
    saved = Map.new(@env_keys, fn k -> {k, System.get_env(k)} end)

    on_exit(fn ->
      Enum.each(saved, fn
        {k, nil} -> System.delete_env(k)
        {k, v} -> System.put_env(k, v)
      end)
    end)

    Enum.each(@env_keys, &System.delete_env/1)
    :ok
  end

  describe "s-1070 site-scoped dev runtime config" do
    test "reads AUTH_JWT_ISSUER and AUTH_JWT_AUDIENCE in :dev" do
      System.put_env("AUTH_JWT_ISSUER", "alchemy-lab-a-auth")
      System.put_env("AUTH_JWT_AUDIENCE", "alchemy-lab-a-platform")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      assets_cfg = Keyword.fetch!(runtime, :assets)

      assert Keyword.fetch!(assets_cfg, :auth_jwt_issuer) == "alchemy-lab-a-auth"
      assert Keyword.fetch!(assets_cfg, :auth_jwt_audience) == "alchemy-lab-a-platform"
    end

    test "ignores blank AUTH_JWT_* env vars in :dev" do
      System.put_env("AUTH_JWT_ISSUER", "   ")
      System.put_env("AUTH_JWT_AUDIENCE", "")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      assets_cfg = Keyword.get(runtime, :assets, [])

      refute Keyword.has_key?(assets_cfg, :auth_jwt_issuer)
      refute Keyword.has_key?(assets_cfg, :auth_jwt_audience)
    end

    test "ignores AUTH_JWT_* env vars in :test" do
      System.put_env("AUTH_JWT_ISSUER", "alchemy-lab-a-auth")
      System.put_env("AUTH_JWT_AUDIENCE", "alchemy-lab-a-platform")

      runtime = Config.Reader.read!("config/runtime.exs", env: :test)
      assets_cfg = Keyword.get(runtime, :assets, [])

      refute Keyword.has_key?(assets_cfg, :auth_jwt_issuer)
      refute Keyword.has_key?(assets_cfg, :auth_jwt_audience)
    end
  end
end
