defmodule Assets.Blobs.PublicRead do
  @moduledoc """
  Explicit operator-configured public read allowlist for CAS blobs (s-1116).

  Guarantees:
  - Empty (`[]`) by default; no blob is publicly readable without explicit opt-in.
  - Keeps `cas_objects` free of an `access` column (preserving x006f invariants).
  - Validates and lowercases 64-hex BLAKE3 digests; malformed entries are ignored fail-closed.

  Non-guarantees:
  - User-initiated uploads, BlobGrant issuance, or Market License Token validation.
  """

  @blake3_regex ~r/\A[0-9a-f]{64}\z/

  @doc "True iff `blake3` is explicitly listed in `:assets, :public_read_blake3s`."
  @spec public?(term()) :: boolean()
  def public?(blake3) when is_binary(blake3) do
    down = String.downcase(blake3)

    if Regex.match?(@blake3_regex, down) do
      configured_set() |> MapSet.member?(down)
    else
      false
    end
  end

  def public?(_), do: false

  defp configured_set do
    Application.get_env(:assets, :public_read_blake3s, [])
    |> List.wrap()
    |> Enum.reduce(MapSet.new(), &put_valid_blake3/2)
  end

  defp put_valid_blake3(entry, acc) when is_binary(entry) do
    down = String.downcase(String.trim(entry))
    if Regex.match?(@blake3_regex, down), do: MapSet.put(acc, down), else: acc
  end

  defp put_valid_blake3(_entry, acc), do: acc
end
