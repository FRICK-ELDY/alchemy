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

  defmodule ErrorEngine do
    @behaviour World.Verifier.RippleEngine

    @impl true
    def verify_ripple(_room_id, _kind, _ctx), do: {:error, {:secret_dsn, "postgres://secret"}}
  end

  defmodule UnexpectedEngine do
    @behaviour World.Verifier.RippleEngine

    @impl true
    def verify_ripple(_room_id, _kind, _ctx), do: :unexpected_return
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

  test "DefaultRippleEngine allows owner canonical despawns and empty lists on :save" do
    owner = "owner-sub"
    ctx_owner = %{actor_sub: owner, owner_sub: owner, canonical_despawns: [1, 2, 3]}
    assert :ok = Verifier.verify_ripple("room", :save, ctx_owner)
    assert :ok = Verifier.verify_ripple("room", :save, %{canonical_despawns: []})
  end

  test "DefaultRippleEngine rejects non-owner and missing actor canonical despawns on :save" do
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

  test "DefaultRippleEngine enforces fail-closed invariants on :room_snapshot" do
    owner = "owner-sub"
    editor = "editor-sub"
    host = "host-sub"
    stranger = "stranger-sub"

    assert {:reject, :missing_actor_sub} =
             Verifier.verify_ripple("room", :room_snapshot, %{owner_sub: owner})

    assert {:reject, :missing_owner_sub} =
             Verifier.verify_ripple("room", :room_snapshot, %{actor_sub: owner})

    assert :ok =
             Verifier.verify_ripple("room", :room_snapshot, %{
               operation: :append_scene_entry,
               actor_sub: editor,
               owner_sub: owner,
               editor_subs: [editor]
             })

    assert {:reject, :snapshot_actor_forbidden} =
             Verifier.verify_ripple("room", :room_snapshot, %{
               operation: :append_scene_entry,
               actor_sub: stranger,
               owner_sub: owner,
               editor_subs: [editor]
             })

    assert :ok =
             Verifier.verify_ripple("room", :room_snapshot, %{
               operation: :manifest_seal,
               actor_sub: host,
               owner_sub: owner,
               active_host_sub: host
             })

    assert {:reject, :snapshot_actor_forbidden} =
             Verifier.verify_ripple("room", :room_snapshot, %{
               operation: :manifest_seal,
               actor_sub: stranger,
               owner_sub: owner,
               active_host_sub: host
             })
  end

  test "DefaultRippleEngine enforces fail-closed invariants on :ownership" do
    owner = "owner-sub"
    eligible = "eligible-sub"
    stranger = "stranger-sub"

    assert {:reject, :missing_actor_sub} = Verifier.verify_ripple("room", :ownership, %{})

    assert {:reject, :missing_owner_sub} =
             Verifier.verify_ripple("room", :ownership, %{actor_sub: owner})

    assert :ok =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :set_visibility,
               actor_sub: owner,
               owner_sub: owner
             })

    assert {:reject, :ownership_owner_required} =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :set_visibility,
               actor_sub: stranger,
               owner_sub: owner
             })

    assert :ok =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :handover,
               actor_sub: owner,
               owner_sub: owner,
               target_sub: eligible,
               eligible_host_subs: [eligible],
               denied_subs: []
             })

    assert {:reject, :ownership_escalation_forbidden} =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :handover,
               actor_sub: owner,
               owner_sub: owner,
               target_sub: stranger,
               eligible_host_subs: [eligible],
               denied_subs: []
             })

    assert {:reject, :ownership_escalation_forbidden} =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :handover,
               actor_sub: eligible,
               owner_sub: owner,
               active_host_sub: eligible,
               target_sub: owner,
               eligible_host_subs: [eligible],
               denied_subs: [eligible]
             })

    assert :ok =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :set_allow_federated_exhibit,
               actor_sub: owner,
               owner_sub: owner
             })

    assert {:reject, :ownership_owner_required} =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :set_allow_federated_exhibit,
               actor_sub: stranger,
               owner_sub: owner
             })

    assert :ok =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :accept_handover,
               actor_sub: eligible,
               owner_sub: owner,
               handover_candidate_sub: eligible,
               denied_subs: []
             })

    assert {:reject, :ownership_escalation_forbidden} =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :accept_handover,
               actor_sub: stranger,
               owner_sub: owner,
               handover_candidate_sub: eligible,
               denied_subs: []
             })

    assert :ok =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :takeover,
               actor_sub: eligible,
               owner_sub: owner,
               eligible_host_subs: [eligible],
               denied_subs: []
             })

    assert {:reject, :ownership_escalation_forbidden} =
             Verifier.verify_ripple("room", :ownership, %{
               operation: :takeover,
               actor_sub: eligible,
               owner_sub: owner,
               eligible_host_subs: [eligible],
               denied_subs: [eligible]
             })
  end

  test "DefaultRippleEngine enforces fail-closed invariants on :grant" do
    owner = "owner-sub"
    guest = "guest-sub"
    denied = "denied-sub"

    assert {:reject, :missing_actor_sub} = Verifier.verify_ripple("room", :grant, %{})

    assert {:reject, :missing_owner_sub} =
             Verifier.verify_ripple("room", :grant, %{actor_sub: guest})

    assert :ok =
             Verifier.verify_ripple("room", :grant, %{
               operation: :room_token,
               actor_sub: guest,
               owner_sub: owner,
               role: "guest",
               denied_subs: [denied]
             })

    assert {:reject, :grant_actor_denied} =
             Verifier.verify_ripple("room", :grant, %{
               operation: :room_token,
               actor_sub: denied,
               owner_sub: owner,
               role: "guest",
               denied_subs: [denied]
             })

    assert {:reject, :grant_role_forbidden} =
             Verifier.verify_ripple("room", :grant, %{
               operation: :room_token,
               actor_sub: guest,
               owner_sub: owner,
               role: "host",
               active_host_sub: owner,
               denied_subs: []
             })

    assert {:reject, :grant_role_forbidden} =
             Verifier.verify_ripple("room", :grant, %{
               operation: :room_token,
               actor_sub: guest,
               owner_sub: owner,
               role: "admin"
             })

    assert {:reject, :grant_role_forbidden} =
             Verifier.verify_ripple("room", :grant, %{
               operation: :room_token,
               actor_sub: guest,
               owner_sub: owner
             })

    assert {:reject, :grant_role_forbidden} =
             Verifier.verify_ripple("room", :grant, %{
               operation: :place_read,
               actor_sub: guest,
               owner_sub: owner
             })

    assert :ok =
             Verifier.verify_ripple("room", :grant, %{
               operation: :place_read,
               actor_sub: guest,
               owner_sub: owner,
               role: "guest",
               extra_blake3: []
             })

    assert {:reject, :grant_escalation_forbidden} =
             Verifier.verify_ripple("room", :grant, %{
               operation: :place_read,
               actor_sub: guest,
               owner_sub: owner,
               role: "guest",
               extra_blake3: [String.duplicate("a", 64)]
             })
  end

  test "DefaultRippleEngine allows extensible non-core kinds" do
    assert :ok = Verifier.verify_ripple("room", :custom_extension_kind, %{})
  end

  test "DefaultRippleEngine fails closed on non-map context for core kinds" do
    alias World.Verifier.DefaultRippleEngine

    for kind <- [:save, :room_snapshot, :ownership, :grant] do
      assert {:reject, :invalid_context} =
               DefaultRippleEngine.verify_ripple("room", kind, :not_a_map)
    end
  end

  test "NoopRippleEngine always returns :ok when injected" do
    Application.put_env(:world, :ripple_engine, NoopRippleEngine)
    assert :ok = Verifier.verify_ripple("room", :save, %{canonical_despawns: [1]})
    assert :ok = Verifier.verify_ripple("room", :ownership, %{})
    assert :ok = Verifier.verify_ripple("room", :grant, %{})
    assert :ok = Verifier.verify_ripple("room", :room_snapshot, %{})
  end

  test "configured ripple_engine is injected through Verifier façade and normalized by check_ripple" do
    Application.put_env(:world, :ripple_engine, RejectEngine)
    assert {:reject, :fixture} = Verifier.verify_ripple("room", :ownership, %{})
    assert {:error, :ripple_rejected} = Verifier.check_ripple("room", :ownership, %{})

    assert {:error, :destructive_save_rejected} =
             Verifier.check_ripple("room", :save, %{}, :destructive_save_rejected)

    Application.put_env(:world, :ripple_engine, ErrorEngine)
    assert {:error, :ripple_verification_failed} = Verifier.check_ripple("room", :grant, %{})

    Application.put_env(:world, :ripple_engine, UnexpectedEngine)

    assert {:error, :ripple_verification_failed} =
             Verifier.check_ripple("room", :room_snapshot, %{})
  end

  test "moduledoc states live computation is not guaranteed and Save uses verify_ripple" do
    # Intentional string pins: keep overview / Verifier guarantee wording aligned (x0112 / P1-2).
    {:docs_v1, _, :elixir, _, %{"en" => moduledoc}, _, _} = Code.fetch_docs(World.Verifier)
    assert moduledoc =~ "live host computation correctness"
    assert moduledoc =~ "not pursued"
    assert moduledoc =~ "Production Save calls"
  end
end
