defmodule World.Verifier.RippleEngine do
  @moduledoc """
  Behaviour for **ripple** (room-external) operation verification hooks.

  Guarantees: OSS (`world-server`) keeps this injection surface. Save production
  path calls `verify_ripple/3` with `:save`; default `DefaultRippleEngine`
  enforces owner-only canonical despawn. Callers for RoomSnapshot / ownership /
  grant may resolve `:world, :ripple_engine` the same way.
  Non-guarantees: live Frame / XPBD physical correctness — Alchemy does **not**
  Spot-Check host computation (plan B; see trust-boundary). Concrete proprietary
  scoring belongs in private modules configured via `:world, :ripple_engine`.
  """

  @type room_id :: String.t()

  @typedoc """
  Kind of room-external operation under review.

  Extensible atoms are allowed so proprietary engines can add kinds without
  OSS churn; core kinds are `:save`, `:room_snapshot`, `:ownership`, `:grant`.
  """
  @type kind :: :save | :room_snapshot | :ownership | :grant | atom()

  @typedoc "Opaque context (schema payload, `op_chain_hash`, actor `sub`, etc.)."
  @type context :: map()

  @typedoc "Outcome of a ripple verification pass."
  @type result ::
          :ok
          | {:reject, reason :: term()}
          | {:error, term()}

  @callback verify_ripple(room_id(), kind(), context()) :: result()
end
