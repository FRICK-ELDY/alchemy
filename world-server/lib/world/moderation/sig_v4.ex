defmodule World.Moderation.SigV4 do
  @moduledoc """
  x0153: minimal AWS Signature Version 4 (header auth, `s3` service) over `:crypto` only, so the
  quarantine bucket needs no new Hex dependency (`:req` does the HTTP).

  Guarantees: deterministic signing for a given `(method, uri, headers, payload, credentials,
  now)`; the signed headers always include `host`, `x-amz-content-sha256` and `x-amz-date`;
  path segments are single-encoded (S3 rule); the secret never leaves this module (only the
  derived signature is returned).

  Non-guarantees: presigned URLs, chunked / streaming payload signing, SigV4a, session tokens,
  query-string normalisation beyond sort-and-encode, or that the endpoint honours the request.
  """

  @algorithm "AWS4-HMAC-SHA256"

  @type credentials :: %{
          required(:access_key_id) => String.t(),
          required(:secret_access_key) => String.t(),
          required(:region) => String.t()
        }

  @doc """
  Headers to send for `method` on `uri` with `payload`: the caller's `extra_headers` plus
  `x-amz-date`, `x-amz-content-sha256` and `authorization` (`host` is signed but left to the HTTP
  client, which derives the same value from the URL).
  """
  @spec sign(
          String.t(),
          URI.t(),
          [{String.t(), String.t()}],
          iodata(),
          credentials(),
          DateTime.t()
        ) ::
          [{String.t(), String.t()}]
  def sign(method, %URI{} = uri, extra_headers, payload, creds, %DateTime{} = now)
      when is_binary(method) and is_list(extra_headers) do
    amz_date = amz_date(now)
    date = binary_part(amz_date, 0, 8)
    payload_hash = hex(:crypto.hash(:sha256, payload))

    base = [
      {"x-amz-content-sha256", payload_hash},
      {"x-amz-date", amz_date}
    ]

    own = Enum.map(extra_headers, fn {k, v} -> {String.downcase(k), String.trim(v)} end)
    signed = Enum.sort_by([{"host", host_header(uri)} | own ++ base], &elem(&1, 0))

    canonical_headers = Enum.map_join(signed, "", fn {k, v} -> k <> ":" <> v <> "\n" end)
    signed_names = Enum.map_join(signed, ";", &elem(&1, 0))

    canonical_request =
      Enum.join(
        [
          String.upcase(method),
          canonical_uri(uri.path),
          canonical_query(uri.query),
          canonical_headers,
          signed_names,
          payload_hash
        ],
        "\n"
      )

    scope = Enum.join([date, creds.region, "s3", "aws4_request"], "/")

    string_to_sign =
      Enum.join(
        [@algorithm, amz_date, scope, hex(:crypto.hash(:sha256, canonical_request))],
        "\n"
      )

    signature =
      creds.secret_access_key
      |> signing_key(date, creds.region)
      |> hmac(string_to_sign)
      |> hex()

    authorization =
      "#{@algorithm} Credential=#{creds.access_key_id}/#{scope}, " <>
        "SignedHeaders=#{signed_names}, Signature=#{signature}"

    own ++ base ++ [{"authorization", authorization}]
  end

  @doc false
  def amz_date(%DateTime{} = now) do
    now |> DateTime.shift_zone!("Etc/UTC") |> Calendar.strftime("%Y%m%dT%H%M%SZ")
  end

  defp signing_key(secret, date, region) do
    ("AWS4" <> secret)
    |> hmac(date)
    |> hmac(region)
    |> hmac("s3")
    |> hmac("aws4_request")
  end

  defp hmac(key, data), do: :crypto.mac(:hmac, :sha256, key, data)

  defp hex(bin), do: Base.encode16(bin, case: :lower)

  # Same value the HTTP client derives from the URL (default port omitted).
  defp host_header(%URI{host: host, port: port, scheme: scheme}) do
    if is_nil(port) or port == URI.default_port(scheme), do: host, else: "#{host}:#{port}"
  end

  # S3: URI-encode every path segment once; keep `/`.
  defp canonical_uri(nil), do: "/"
  defp canonical_uri(""), do: "/"

  defp canonical_uri(path) do
    path
    |> String.split("/")
    |> Enum.map_join("/", fn seg -> seg |> URI.decode() |> encode() end)
  end

  defp canonical_query(nil), do: ""
  defp canonical_query(""), do: ""

  defp canonical_query(query) do
    query
    |> URI.query_decoder()
    |> Enum.map(fn {k, v} -> {encode(k), encode(v)} end)
    |> Enum.sort()
    |> Enum.map_join("&", fn {k, v} -> k <> "=" <> v end)
  end

  # RFC 3986 unreserved set; everything else percent-encoded with upper-case hex.
  defp encode(value), do: URI.encode(value, &unreserved?/1)

  defp unreserved?(c) when c in ?a..?z or c in ?A..?Z or c in ?0..?9, do: true
  defp unreserved?(c) when c in [?-, ?_, ?., ?~], do: true
  defp unreserved?(_), do: false
end
