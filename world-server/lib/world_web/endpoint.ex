defmodule WorldWeb.Endpoint do
  use Phoenix.Endpoint, otp_app: :world

  plug Plug.RequestId

  # Read the dev-only login body here, before telemetry and generic parsers.
  plug WorldWeb.Plugs.DevGuestLogin

  plug Plug.Telemetry, event_prefix: [:phoenix, :endpoint]

  # x0167: optional Guest public shell (WEB_GUEST_STATIC_DIR); no-op when unset.
  plug WorldWeb.Plugs.WebGuestStatic

  # x0153: voice-report bodies are read later, bounded, after auth / rate limit — never by the
  # generic parser below or the PoP raw-body cache.
  plug WorldWeb.Plugs.DeferVoiceReportBody

  # x0081: stash raw body for host HTTP PoP before JSON decode.
  plug Plug.Parsers,
    parsers: [:urlencoded, :multipart, :json],
    pass: ["*/*"],
    json_decoder: Phoenix.json_library(),
    body_reader: {WorldWeb.CacheBodyReader, :read_body, []}

  plug Plug.MethodOverride
  plug Plug.Head
  plug WorldWeb.Router
end
