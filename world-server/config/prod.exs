import Config

# API-only Endpoint (no Plug.Static / priv/static). Do not set
# cache_static_manifest — that path would ERROR at boot without mix phx.digest
# and world never serves digested assets (#353).
config :world, WorldWeb.Endpoint, server: true

config :logger, level: :info
