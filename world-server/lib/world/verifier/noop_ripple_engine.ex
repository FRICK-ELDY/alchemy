defmodule World.Verifier.NoopRippleEngine do
  @moduledoc """
  Default ripple engine: always `:ok`.

  Proprietary ripple heuristics may replace this via `:world, :ripple_engine`.
  Does **not** audit live host Frames (Spot-Check abandoned).
  """

  @behaviour World.Verifier.RippleEngine

  @impl true
  def verify_ripple(_room_id, _kind, _context), do: :ok
end
