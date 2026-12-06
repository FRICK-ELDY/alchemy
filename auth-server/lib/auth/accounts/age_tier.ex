defmodule Auth.Accounts.AgeTier do
  @moduledoc """
  Declared `birthday` → `age_tier` for JWT claims.

  Guarantees consistent tier derivation from the self-attested date.
  Does not prove real-world age, parental consent, or identity.

  Age is calendar years since birthday on the given UTC date: the anniversary
  `{month, day}` must have been reached. A Feb 29 birthday therefore becomes
  13 / 18 on Mar 1 in common years (same `{month, day}` comparison rule).
  """

  @type tier :: String.t()

  @min_register_age 13
  @adult_age 18

  @doc """
  True when the declared birthday makes the person at least 13 on `today`
  (UTC calendar date). Used as the COPPA registration gate.
  """
  @spec eligible_to_register?(Date.t(), Date.t()) :: boolean()
  def eligible_to_register?(%Date{} = birthday, %Date{} = today \\ Date.utc_today()) do
    years_since(birthday, today) >= @min_register_age
  end

  @doc """
  Returns `"minor"` (under 18) or `"adult"` (18+).

  Registration rejects under-13 via `MinimumAge`. Pre-gate legacy rows that are
  still under 13 also map to `"minor"` so JWT issuance stays total; auth does
  not lock those accounts out at token issue time.
  """
  @spec from_birthday(Date.t(), Date.t()) :: tier()
  def from_birthday(%Date{} = birthday, %Date{} = today \\ Date.utc_today()) do
    if years_since(birthday, today) >= @adult_age, do: "adult", else: "minor"
  end

  @doc false
  @spec valid_claim?(term()) :: boolean()
  def valid_claim?(value) when value in ["minor", "adult"], do: true
  def valid_claim?(_), do: false

  defp years_since(%Date{} = birthday, %Date{} = today) do
    years = today.year - birthday.year

    if {today.month, today.day} >= {birthday.month, birthday.day} do
      years
    else
      years - 1
    end
  end
end
