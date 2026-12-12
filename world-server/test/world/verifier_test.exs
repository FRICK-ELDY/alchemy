defmodule World.VerifierTest do
  use ExUnit.Case, async: false

  alias World.Verifier
  alias World.Verifier.DefaultRippleEngine
  alias World.Verifier.NoopRippleEngine

  defmodule RejectEngine do
    @behaviour World.Verifier.RippleEngine

    @impl true
    def verify_ripple(_room_id, _kind, _ctx), do: {:reject, :fixture}
  end

  setup do
    previous = Application.get_env(:world, :ripple_engine)
    Application.put_env(:world, :ripple_engine, DefaultRippleEngine)

    on_exit(fn ->
      if previous do
        Application.put_env(:world, :ripple_engine, previous)
      else
        Application.delete_env(:world, :ripple_engine)
      end
    end)

    :ok
  end

  test "DefaultRippleEngine allows owner canonical despawns and empty lists" do
    owner = "owner-sub"
    ctx_owner = %{actor_sub: owner, owner_sub: owner, canonical_despawns: [1, 2, 3]}
    assert :ok = Verifier.verify_ripple("room", :save, ctx_owner)
    assert :ok = Verifier.verify_ripple("room", :save, %{canonical_despawns: []})
  end

  test "DefaultRippleEngine rejects non-owner and missing actor canonical despawns" do
    owner = "owner-sub"
    editor = "editor-sub"

    assert {:reject, :canonical_despawn_forbidden} =
             Verifier.verify_ripple("room", :save, %{
               actor_sub: editor,
               owner_sub: owner,
               canonical_despawns: [42]
             })

    assert {:reject, :canonical_despawn_forbidden} =
             Verifier.verify_ripple("room", :save, %{
               owner_sub: owner,
               canonical_despawns: [42]
             })
  end

  test "DefaultRippleEngine is :ok for non-save kinds" do
    assert :ok = Verifier.verify_ripple("room", :ownership, %{})
    assert :ok = Verifier.verify_ripple("room", :grant, %{canonical_despawns: [1]})
  end

  test "NoopRippleEngine always returns :ok when injected" do
    previous = Application.get_env(:world, :ripple_engine)
    Application.put_env(:world, :ripple_engine, NoopRippleEngine)

    try do
      assert :ok = Verifier.verify_ripple("room", :save, %{canonical_despawns: [1]})
    after
      Application.put_env(:world, :ripple_engine, previous || DefaultRippleEngine)
    end
  end

  test "configured ripple_engine is injected through Verifier façade" do
    previous = Application.get_env(:world, :ripple_engine)
    Application.put_env(:world, :ripple_engine, RejectEngine)

    try do
      assert {:reject, :fixture} = Verifier.verify_ripple("room", :ownership, %{})
    after
      Application.put_env(:world, :ripple_engine, previous || DefaultRippleEngine)
    end
  end

  test "moduledoc states live computation is not guaranteed and Save uses verify_ripple" do
    # Intentional string pins: keep overview / Verifier guarantee wording aligned (x0112 / P1-2).
    {:docs_v1, _, :elixir, _, %{"en" => moduledoc}, _, _} = Code.fetch_docs(World.Verifier)
    assert moduledoc =~ "live host computation correctness"
    assert moduledoc =~ "not pursued"
    assert moduledoc =~ "Production Save calls"
  end
end
