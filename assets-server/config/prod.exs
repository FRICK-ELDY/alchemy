import Config

config :logger, level: :info

# s-1203: production never inherits the dev Origin Cert key path or auto-generation.
config :assets,
  cert_signing_private_key_path: nil,
  cert_signing_generate_key_on_startup: false
