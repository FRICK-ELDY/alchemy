defmodule World.Verifier.NoopRippleEngine do
  @moduledoc """
  Always-`:ok` ripple engine (tests / private base).

  Production default is `World.Verifier.DefaultRippleEngine` (Save ACL).
  Inject this via `:world, :ripple_engine` when a pure pass-through is needed.
  Does **not** audit live host Frames (Spot-Check abandoned).
  """

  @behaviour World.Verifier.RippleEngine

  @impl true
  def verify_ripple(_room_id, _kind, _context), do: :ok
end
