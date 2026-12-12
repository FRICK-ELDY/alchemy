defmodule World.Verifier do
  @moduledoc """
  Façade for **ripple** (room-external) operation verification.

  Guarantees: resolves `:world, :ripple_engine` (default `DefaultRippleEngine`) so
  proprietary engines can inject without editing this OSS tree. Schema /
  ManifestSeal / size gates on Save and related HTTP paths remain the primary
  OSS defenses; this Behaviour is the reserved extension hook beside them.
  Production Save calls `verify_ripple(room_id, :save, ctx)` from
  `World.Rooms.Scene` (permission-based canonical despawn ACL in the default
  engine). `op_chain_hash` folding and catchup verification live on host/client
  (EditCommit / edit_log / snapshot), not on world HTTP Save.
  Non-guarantees: **live host computation correctness** — Frame Spot-Check is
  not pursued (plan B). Signature / liveliness / failover paths do not imply
  physical re-simulation. Detailed proprietary heuristics stay behind
  `World.Verifier.RippleEngine` in private plugins when needed.
  """

  @spec verify_ripple(String.t(), World.Verifier.RippleEngine.kind(), map()) ::
          World.Verifier.RippleEngine.result()
  def verify_ripple(room_id, kind, context \\ %{})
      when is_binary(room_id) and is_atom(kind) and is_map(context) do
    engine().verify_ripple(room_id, kind, context)
  end

  defp engine do
    Application.get_env(:world, :ripple_engine, World.Verifier.DefaultRippleEngine)
  end
end
