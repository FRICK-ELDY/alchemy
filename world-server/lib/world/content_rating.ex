defmodule World.ContentRating do
  @moduledoc """
  Room content rating (x0146): `all_ages` / `adult_social` / `nsfw`.

  Names mirror `protocol/proto/zoning.proto` (`ContentRating`, x0144): the proto constant
  `CONTENT_RATING_<NAME>` maps to the lowercase string `<name>` (`ALL_AGES` → `all_ages`).
  `CONTENT_RATING_UNSPECIFIED` has no string form and is rejected as invalid. Stored as that
  string on the Room ledger row; default is `all_ages`.

  Guarantees: a closed set of valid names; one access predicate (`authorize/2`) so the
  catalog, Token / Allocation issue, show, takeover, handover / accept and create paths
  agree: a `"minor"` viewer never passes an adult rating.
  Non-guarantees: real-world age proof (the tier is self-declared and carried by the auth
  JWT — see `World.AgeTier`); federation / P2P policy. Promote-time key rotation lives in
  `World.Rooms.RoomKey.promote_content_rating/3` (x0147); `rank/1` only orders the bands.
  """

  @ratings ~w(all_ages adult_social nsfw)
  @default "all_ages"
  @minor_allowed ~w(all_ages)

  @type t :: String.t()

  @spec ratings() :: [t()]
  def ratings, do: @ratings

  @spec default() :: t()
  def default, do: @default

  @spec valid?(term()) :: boolean()
  def valid?(v) when is_binary(v), do: v in @ratings
  def valid?(_), do: false

  @spec parse(term()) :: {:ok, t()} | {:error, :invalid_content_rating}
  def parse(v) when is_binary(v) do
    if valid?(v), do: {:ok, v}, else: {:error, :invalid_content_rating}
  end

  def parse(_), do: {:error, :invalid_content_rating}

  @doc """
  Strictness order (`all_ages` < `adult_social` < `nsfw`) for promote-only changes (x0147).
  Raises on an invalid rating — callers must `parse/1` first.
  """
  @spec rank(t()) :: 0..2
  def rank("all_ages"), do: 0
  def rank("adult_social"), do: 1
  def rank("nsfw"), do: 2

  @doc "True when `to` is strictly stricter than `from` (a promotion, x0147)."
  @spec promotion?(t(), t()) :: boolean()
  def promotion?(from, to), do: rank(to) > rank(from)

  @doc """
  Ratings a viewer of `age_tier` may list / enter. Fail-closed: anything other than
  `"adult"` is treated as `"minor"`.
  """
  @spec allowed_for(String.t() | term()) :: [t()]
  def allowed_for("adult"), do: @ratings
  def allowed_for(_age_tier), do: @minor_allowed

  @doc """
  Hard AccessGate predicate: `:ok` when `age_tier` may enter a room rated `rating`.
  Unknown ratings and unknown tiers are rejected (fail-closed).
  """
  @spec authorize(term(), String.t() | term()) :: :ok | {:error, :content_rating_forbidden}
  def authorize(rating, age_tier) do
    if rating in allowed_for(age_tier) do
      :ok
    else
      {:error, :content_rating_forbidden}
    end
  end
end
