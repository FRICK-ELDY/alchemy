defmodule World.ProtocolTestdataTest do
  @moduledoc "P1-3: the fixture locator fails explicitly and never skips (pure filesystem logic)."
  use ExUnit.Case, async: true

  @moduletag :tmp_dir

  alias World.TestProtocolTestdata, as: Testdata

  test "env wins over the relative path", %{tmp_dir: tmp} do
    File.mkdir_p!(Path.join(tmp, "audio"))
    assert {:ok, audio} = Testdata.audio_dir(tmp, "/nonexistent")
    assert audio == Path.join(tmp, "audio")
  end

  test "env set but missing never falls back to a valid relative path", %{tmp_dir: tmp} do
    File.mkdir_p!(Path.join(tmp, "relative/audio"))
    missing = Path.join(tmp, "missing")

    assert {:error, message} = Testdata.audio_dir(missing, Path.join(tmp, "relative"))
    assert message =~ "is set but"
    assert message =~ Path.join(missing, "audio")
  end

  test "unset or empty env uses the relative path", %{tmp_dir: tmp} do
    File.mkdir_p!(Path.join(tmp, "audio"))
    expected = {:ok, Path.join(tmp, "audio")}
    assert Testdata.audio_dir(nil, tmp) == expected
    assert Testdata.audio_dir("", tmp) == expected
  end

  test "neither available is an explicit error naming the env var and the path tried", %{
    tmp_dir: tmp
  } do
    tried = Path.join([tmp, "missing", "audio"])

    for env <- [nil, ""] do
      assert {:error, message} = Testdata.audio_dir(env, Path.join(tmp, "missing"))
      assert message =~ Testdata.env_var()
      assert message =~ "not found"
      assert message =~ tried
    end
  end
end
