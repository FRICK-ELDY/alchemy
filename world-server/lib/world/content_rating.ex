defmodule World.ContentRating do
  @moduledoc """
  Room content rating (x0146 / s-1125): `all_ages` / `adult_social` / `nsfw`.

  HTTP Room API only (s-1125 retired `protocol/proto/zoning.proto` and confirmed that
  neither `age_tier` nor `content_rating` is carried on peer-to-peer Zenoh wire messages).
  Unknown / empty values are rejected as invalid. Stored as that lowercase string on the
  Room ledger row; default is `all_ages`.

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
