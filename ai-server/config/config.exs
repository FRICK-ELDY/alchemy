import Config

# 標準出力（stdout）は親子フレーム専用のため、診断ログはすべて stderr へ送る。
config :logger, :default_handler,
  config: %{
    type: :standard_error
  }

config :logger, :default_formatter,
  format: "$time $metadata[$level] $message\n",
  metadata: [:event, :kind, :status, :error_code, :duration_ms, :in_flight_count]
