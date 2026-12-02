defmodule World.VerifierTest do
  use ExUnit.Case, async: false

  alias World.Verifier
  alias World.Verifier.NoopRippleEngine

  defmodule RejectEngine do
    @behaviour World.Verifier.RippleEngine

    @impl true
    def verify_ripple(_room_id, _kind, _ctx), do: {:reject, :fixture}
  end

  setup do
    previous = Application.get_env(:world, :ripple_engine)
    Application.put_env(:world, :ripple_engine, NoopRippleEngine)

    on_exit(fn ->
      if previous do
        Application.put_env(:world, :ripple_engine, previous)
      else
        Application.delete_env(:world, :ripple_engine)
      end
    end)

    :ok
  end

  test "default NoopRippleEngine always returns :ok" do
    assert :ok = Verifier.verify_ripple("room", :save, %{op_chain_hash: <<0::256>>})
  end

  test "configured ripple_engine is injected through Verifier façade" do
    Application.put_env(:world, :ripple_engine, RejectEngine)

    assert {:reject, :fixture} = Verifier.verify_ripple("room", :ownership, %{})
  end

  test "moduledoc states live computation is not guaranteed and ripple is unwired" do
    # Intentional string pins: keep overview / Verifier guarantee wording aligned (x0112).
    {:docs_v1, _, :elixir, _, %{"en" => moduledoc}, _, _} = Code.fetch_docs(World.Verifier)
    assert moduledoc =~ "live host computation correctness"
    assert moduledoc =~ "not pursued"
    assert moduledoc =~ "No production caller invokes"
  end
end
