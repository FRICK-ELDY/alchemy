defmodule World.Federation.AssetAuthority do
  @moduledoc """
  Strict public DNS authority validator for federated external `alch://` asset hosts (s-1116).

  Guarantees:
  - Accepts only canonical public DNS hostnames matching `World.AssetUri` /
    `alchemy_protocol::is_valid_public_dns_authority` (lowercase ASCII, 2+ labels,
    1..253 bytes, label length 1..63, `[a-z0-9-]` with no leading/trailing `-`,
    alphabetic TLD >= 2 chars).
  - Fail-closed rejects IPv4/IPv6 literals, ports, schemes, paths, userinfo, whitespace,
    control characters, single-label hosts, trailing dots, and reserved/private TLDs
    (`.local`, `.localhost`, `.internal`, `.lan`, `.home`, `.arpa`, `.intranet`,
    `.corp`, `.private`, `.invalid`, `.test`) regardless of lab/local endpoint settings.

  Non-guarantees:
  - Live DNS resolution checks or TLS certificate inspection.
  """

  @forbidden_tlds MapSet.new([
                    "local",
                    "localhost",
                    "internal",
                    "lan",
                    "home",
                    "arpa",
                    "intranet",
                    "corp",
                    "private",
                    "invalid",
                    "test"
                  ])

  @doc """
  Validates and normalizes a public DNS authority string (lowercase, trimmed).

  Returns `{:ok, normalized_authority}` or `{:error, :invalid_asset_authority}`.
  """
  @spec validate(term()) :: {:ok, String.t()} | {:error, :invalid_asset_authority}
  def validate(raw) when is_binary(raw) do
    trimmed = String.trim(raw)
    lower = String.downcase(trimmed)

    if valid?(lower) do
      {:ok, lower}
    else
      {:error, :invalid_asset_authority}
    end
  end

  def validate(_), do: {:error, :invalid_asset_authority}

  @doc "True iff `authority` is already a canonical lowercase public DNS authority."
  @spec valid?(term()) :: boolean()
  def valid?(authority) when is_binary(authority) do
    byte_size(authority) in 1..253 and
      String.valid?(authority) and
      not String.starts_with?(authority, ".") and
      not String.ends_with?(authority, ".") and
      not String.contains?(authority, ["/", ":", "@", "?", "#", "%", "\\", " ", "\t", "\r", "\n"]) and
      not ip_literal?(authority) and
      valid_dns_labels?(String.split(authority, "."))
  end

  def valid?(_), do: false

  defp ip_literal?(host) do
    case :inet.parse_address(String.to_charlist(host)) do
      {:ok, _} -> true
      {:error, _} -> false
    end
  end

  defp valid_dns_labels?(labels) when length(labels) >= 2 do
    tld = List.last(labels)

    Enum.all?(labels, &valid_dns_label?/1) and
      byte_size(tld) >= 2 and
      Regex.match?(~r/\A[a-z]+\z/, tld) and
      not MapSet.member?(@forbidden_tlds, tld)
  end

  defp valid_dns_labels?(_), do: false

  defp valid_dns_label?(label) do
    len = byte_size(label)

    len in 1..63 and
      not String.starts_with?(label, "-") and
      not String.ends_with?(label, "-") and
      Regex.match?(~r/\A[a-z0-9-]+\z/, label)
  end
end
