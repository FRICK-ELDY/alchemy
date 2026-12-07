defmodule WorldWeb.VoiceReportRoute do
  @moduledoc """
  x0153: the one predicate that says "this request is the voice-report route".

  `Plug.Conn.path_info` keeps percent-encoding as sent (`/voice%5Freports`), while
  `Phoenix.Router` decodes every segment before matching. A guard written against the raw
  `path_info` therefore misses an encoded spelling that the router still dispatches — which would
  skip both the body deferral (`WorldWeb.Plugs.DeferVoiceReportBody`) and the `voice_report`
  rate limit. Both compare against `decoded_segments/1` instead, the same view the router has.

  Guarantees: an encoded spelling of the route is recognised exactly like the plain one.
  Non-guarantees: any other route (they keep their own matching); invalid percent-encoding is
  left as-is (the router rejects it itself).
  """

  @segments ["api", "v1", "moderation", "voice_reports"]

  @doc "`path_info` with every segment percent-decoded (undecodable segments are kept raw)."
  @spec decoded_segments([String.t()]) :: [String.t()]
  def decoded_segments(path_info) when is_list(path_info),
    do: Enum.map(path_info, &decode_segment/1)

  @doc "`true` for `POST /api/v1/moderation/voice_reports` in any percent-encoded spelling."
  @spec match?(Plug.Conn.t()) :: boolean()
  def match?(%Plug.Conn{method: "POST", path_info: path_info}),
    do: decoded_segments(path_info) == @segments

  def match?(%Plug.Conn{}), do: false

  defp decode_segment(segment) do
    URI.decode(segment)
  rescue
    ArgumentError -> segment
  end
end
