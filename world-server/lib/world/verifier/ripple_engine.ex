defmodule World.Verifier.RippleEngine do
  @moduledoc """
  Behaviour for **ripple** (room-external) operation verification hooks.

  Guarantees: OSS (`world-server`) keeps only this injection surface. Callers
  that touch Save / RoomSnapshot / ownership / grant paths may resolve
  `:world, :ripple_engine` (default `NoopRippleEngine`).
  Non-guarantees: live Frame / XPBD physical correctness — Alchemy does **not**
  Spot-Check host computation (plan B; see trust-boundary). No production
  caller invokes `verify_ripple/3` yet (injection point only). Concrete
  thresholds or proprietary scoring belong in private modules configured via
  `:world, :ripple_engine`.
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
