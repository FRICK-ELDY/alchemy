defmodule World.Verifier.RippleEngine do
  @moduledoc """
  Behaviour for **ripple** (room-external) operation verification hooks.

  Guarantees: OSS (`world-server`) keeps this injection surface across all four
  core ripple boundaries:
  - `:save` — `World.Rooms.Scene.Save` canonical Save path
  - `:room_snapshot` — canonical scene entry mutation & `ManifestSeal` issuance
  - `:ownership` — room settings, ACLs, deny-list, key rotation, and host succession
  - `:grant` — Room Token / Allocation issuance and `PlaceRead` issuance

  Default `DefaultRippleEngine` enforces OSS permission invariants fail-closed.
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
