defmodule World.AgeTier do
  @moduledoc """
  Viewer age band read from the auth-server access JWT `age_tier` claim (x0145 / x0146).

  Guarantees: `from_claims/1` always returns `"minor"` or `"adult"`; a missing, malformed or
  unknown claim (and anonymous / no-JWT callers) resolves to `"minor"` (fail-closed).
  Non-guarantees: the tier is derived from a self-declared birthday, not proven age; it is
  frozen at JWT issue time (TTL); `"minor"` is **not** strictly "13–17" — legacy under-13
  rows can also carry it (x0145).
  """

  @type t :: String.t()

  @spec from_claims(map() | nil | term()) :: t()
  def from_claims(%{"age_tier" => "adult"}), do: "adult"
  def from_claims(_claims), do: "minor"
end
