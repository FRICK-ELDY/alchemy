defmodule WorldWeb.Plugs.DeferVoiceReportBody do
  @moduledoc """
  x0153: keeps the voice-report body away from the generic `Plug.Parsers` / `CacheBodyReader`.

  Mounted in the Endpoint **before** `Plug.Parsers`. For `POST /api/v1/moderation/voice_reports`
  it marks `body_params` as already fetched (`%{}`), so `Plug.Parsers` neither reads nor caches
  the (possibly multi-MiB) body and `CacheBodyReader` never stashes it as `:raw_body`.
  The body stays **unread** until the controller calls `WorldWeb.VoiceReportBody.read/1`
  — i.e. only after JWT authentication and rate limiting, with a hard byte and time bound.

  Guarantees: other routes are untouched; no body bytes are consumed here.
  Non-guarantees: protection of the transport layer below the plug (Bandit's own limits).
  """

  @behaviour Plug

  @impl true
  def init(opts), do: opts

  @impl true
  def call(
        %Plug.Conn{method: "POST", path_info: ["api", "v1", "moderation", "voice_reports"]} = conn,
        _opts
      ) do
    %{conn | body_params: %{}}
  end

  def call(conn, _opts), do: conn
end
