defmodule World.TosVersionTest do
  # Mutates global app env (`:required_tos_version`, `:allow_anon_tokens`).
  use ExUnit.Case, async: false

  alias World.TosVersion

  setup do
    prev_required = Application.get_env(:world, :required_tos_version)
    prev_anon = Application.get_env(:world, :allow_anon_tokens)
    Application.put_env(:world, :required_tos_version, "2026-07-03")
    Application.put_env(:world, :allow_anon_tokens, false)

    on_exit(fn ->
      restore(:required_tos_version, prev_required)
      restore(:allow_anon_tokens, prev_anon)
    end)
  end

  defp restore(key, nil), do: Application.delete_env(:world, key)
  defp restore(key, value), do: Application.put_env(:world, key, value)

  describe "authorize/1" do
    test "equal version is allowed" do
      assert :ok = TosVersion.authorize(%{"tos_version" => "2026-07-03"})
    end

    test "different, older or newer versions require re-consent (equality, not ordering)" do
      for agreed <- ["2020-01-01", "2099-01-01", "2026-07-03 ", "2026-07-0"] do
        assert {:error, :tos_reconsent_required} =
                 TosVersion.authorize(%{"tos_version" => agreed})
      end
    end

    test "missing / non-string claim requires re-consent" do
      for claims <- [%{}, %{"tos_version" => nil}, %{"tos_version" => 20_260_703}] do
        assert {:error, :tos_reconsent_required} = TosVersion.authorize(claims)
      end
    end

    test "unexpected claims shapes fail closed" do
      for bad <- ["2026-07-03", 1, :claims, []] do
        assert {:error, :tos_reconsent_required} = TosVersion.authorize(bad)
      end
    end

    test "unset or malformed required version refuses everyone (never opens)" do
      for required <- [nil, "", 20_260_703, :atom] do
        if is_nil(required),
          do: Application.delete_env(:world, :required_tos_version),
          else: Application.put_env(:world, :required_tos_version, required)

        assert is_nil(TosVersion.required())

        assert {:error, :tos_reconsent_required} =
                 TosVersion.authorize(%{"tos_version" => "2026-07-03"})

        assert {:error, :tos_reconsent_required} = TosVersion.authorize(%{"tos_version" => ""})
        assert {:error, :tos_reconsent_required} = TosVersion.authorize(%{})
      end
    end

    test "no JWT is allowed only while anon tokens are enabled" do
      assert {:error, :tos_reconsent_required} = TosVersion.authorize(nil)

      Application.put_env(:world, :allow_anon_tokens, true)
      assert :ok = TosVersion.authorize(nil)
    end
  end
end
