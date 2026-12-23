defmodule AiServer.MixProject do
  use Mix.Project

  def project do
    [
      app: :ai_server,
      version: "0.1.0",
      elixir: "~> 1.19",
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      escript: escript(),
      aliases: aliases(),
      package: [
        licenses: ["MPL-2.0"]
      ]
    ]
  end

  def application do
    [
      mod: {AiServer.Application, []},
      extra_applications: [:logger]
    ]
  end

  # s-999: 外部依存ゼロ（Elixir 1.19+ 標準 JSON + OTP のみ）。
  defp deps do
    []
  end

  defp escript do
    [
      main_module: AiServer.CLI,
      name: "ai_server",
      path: "_build/#{Mix.env()}/escript/ai_server"
    ]
  end

  defp aliases do
    [
      precommit: [
        "compile --warnings-as-errors",
        "format",
        "test"
      ]
    ]
  end
end
