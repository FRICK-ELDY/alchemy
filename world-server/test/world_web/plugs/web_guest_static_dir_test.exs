defmodule WorldWeb.Plugs.WebGuestStaticDirTest do
  @moduledoc "s-943: the Web Guest static dir locator fails explicitly and never skips (pure filesystem logic)."
  use ExUnit.Case, async: true

  @moduletag :tmp_dir

  alias World.TestWebGuestStaticDir, as: StaticDir

  test "env wins over the relative path", %{tmp_dir: tmp} do
    env_dir = Path.join(tmp, "env/public")
    relative_dir = Path.join(tmp, "relative/public")
    File.mkdir_p!(env_dir)
    File.mkdir_p!(relative_dir)

    assert {:ok, resolved} = StaticDir.resolve(env_dir, relative_dir)
    assert resolved == env_dir
  end

  test "env set but missing never falls back to a valid relative path", %{tmp_dir: tmp} do
    relative = Path.join(tmp, "relative/public")
    File.mkdir_p!(relative)
    missing = Path.join(tmp, "missing")

    assert {:error, message} = StaticDir.resolve(missing, relative)
    assert message =~ StaticDir.env_var()
    assert message =~ "is set but"
    assert message =~ missing
  end

  test "unset or empty env uses the relative path", %{tmp_dir: tmp} do
    relative = Path.join(tmp, "public")
    File.mkdir_p!(relative)
    expected = {:ok, relative}

    assert StaticDir.resolve(nil, relative) == expected
    assert StaticDir.resolve("", relative) == expected
  end

  test "neither available is an explicit error naming the env var and the path tried", %{
    tmp_dir: tmp
  } do
    tried = Path.join(tmp, "missing")

    for env <- [nil, ""] do
      assert {:error, message} = StaticDir.resolve(env, tried)
      assert message =~ StaticDir.env_var()
      assert message =~ "not found"
      assert message =~ tried
    end
  end
end
