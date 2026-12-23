defmodule Auth.RuntimeConfigTest do
  use ExUnit.Case, async: false

  @env_keys ~w(
    AUTH_DEV_GUEST_ROOM
    JWT_PRIVATE_KEY_PATH
    JWT_ISSUER
    JWT_AUDIENCE
    AUTH_INTERNAL_TOKEN
  )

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
    test "reads JWT_PRIVATE_KEY_PATH, JWT_ISSUER, JWT_AUDIENCE, and AUTH_INTERNAL_TOKEN in :dev" do
      System.put_env("JWT_PRIVATE_KEY_PATH", "/var/lib/alchemy/lab_a_jwt.pem")
      System.put_env("JWT_ISSUER", "alchemy-lab-a-auth")
      System.put_env("JWT_AUDIENCE", "alchemy-lab-a-platform")
      System.put_env("AUTH_INTERNAL_TOKEN", "lab-a-internal-secret")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      auth_cfg = Keyword.fetch!(runtime, :auth)

      assert Keyword.fetch!(auth_cfg, :jwt_private_key_path) == "/var/lib/alchemy/lab_a_jwt.pem"
      assert Keyword.fetch!(auth_cfg, :jwt_issuer) == "alchemy-lab-a-auth"
      assert Keyword.fetch!(auth_cfg, :jwt_audience) == "alchemy-lab-a-platform"
      assert Keyword.fetch!(auth_cfg, :internal_token) == "lab-a-internal-secret"
    end

    test "ignores blank JWT_* env vars in :dev" do
      System.put_env("JWT_PRIVATE_KEY_PATH", "   ")
      System.put_env("JWT_ISSUER", "")
      System.put_env("JWT_AUDIENCE", "  ")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      auth_cfg = Keyword.get(runtime, :auth, [])

      refute Keyword.has_key?(auth_cfg, :jwt_private_key_path)
      refute Keyword.has_key?(auth_cfg, :jwt_issuer)
      refute Keyword.has_key?(auth_cfg, :jwt_audience)
    end

    test "ignores JWT_* env vars in :test" do
      System.put_env("JWT_PRIVATE_KEY_PATH", "/var/lib/alchemy/lab_a_jwt.pem")
      System.put_env("JWT_ISSUER", "alchemy-lab-a-auth")
      System.put_env("JWT_AUDIENCE", "alchemy-lab-a-platform")

      runtime = Config.Reader.read!("config/runtime.exs", env: :test)
      auth_cfg = Keyword.get(runtime, :auth, [])

      refute Keyword.has_key?(auth_cfg, :jwt_private_key_path)
      refute Keyword.has_key?(auth_cfg, :jwt_issuer)
      refute Keyword.has_key?(auth_cfg, :jwt_audience)
    end
  end
end
