defmodule World.RuntimeConfigTest do
  use ExUnit.Case, async: false

  @env_keys ~w(AUTH_INTERNAL_TOKEN)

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
    test "reads AUTH_INTERNAL_TOKEN in :dev" do
      System.put_env("AUTH_INTERNAL_TOKEN", "lab-a-internal-secret")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      world_cfg = Keyword.fetch!(runtime, :world)

      assert Keyword.fetch!(world_cfg, :auth_internal_token) == "lab-a-internal-secret"
    end

    test "ignores blank AUTH_INTERNAL_TOKEN in :dev" do
      System.put_env("AUTH_INTERNAL_TOKEN", "   ")

      runtime = Config.Reader.read!("config/runtime.exs", env: :dev)
      world_cfg = Keyword.get(runtime, :world, [])

      refute Keyword.has_key?(world_cfg, :auth_internal_token)
    end

    test "ignores AUTH_INTERNAL_TOKEN in :test" do
      System.put_env("AUTH_INTERNAL_TOKEN", "lab-a-internal-secret")

      runtime = Config.Reader.read!("config/runtime.exs", env: :test)
      world_cfg = Keyword.get(runtime, :world, [])

      refute Keyword.has_key?(world_cfg, :auth_internal_token)
    end
  end
end
