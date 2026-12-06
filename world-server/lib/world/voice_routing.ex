defmodule World.VoiceRouting do
  @moduledoc """
  Voice path gate (x014b): the single decision point for whether a Room Token holder may
  use a direct peer-to-peer voice path.

  Guarantees (this module): `allow_p2p/1` is a pure function — no I/O, no S2S
  (`AuthAccess` friend lookup) — and returns the constant `false` for **every** input in
  this wave. Callers that stamp its result (`POST /api/v1/rooms/:room_id/tokens` puts
  `allow_p2p` in the response; owned by `WorldWeb.RoomController`) therefore pin each room
  session to the Relay (`zenohd`) path without adding a failure point or latency.
  Non-guarantees: no P2P transport exists yet, so the real predicate (`minor`, non-mutual
  friend, S2S lookup failure → deny) is **not** implemented here; it is added inside
  `allow_p2p/1` in the wave that introduces P2P. Does not prevent modified clients from
  exchanging IPs over channels outside Alchemy, and does not hide the peer's IP from the
  Relay / world. `age_tier` is self-declared (see `World.AgeTier`).
  """

  @doc """
  Whether a caller with the given `age_tier` (see `World.AgeTier`) may use direct P2P voice.
  Constant `false` this wave; the argument is accepted so the P2P wave can use it without
  changing call sites.
  """
  @spec allow_p2p(term()) :: false
  def allow_p2p(_age_tier), do: false
end
