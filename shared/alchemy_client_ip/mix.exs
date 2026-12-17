defmodule AlchemyClientIp.MixProject do
  use Mix.Project

  def project do
    [
      app: :alchemy_client_ip,
      version: "0.1.0",
      elixir: "~> 1.19",
      elixirc_paths: elixirc_paths(Mix.env()),
      start_permanent: Mix.env() == :prod,
      deps: deps(),
      docs: docs(),
      package: package(),
      description:
        "Trusted-proxy client IP (CF-Connecting-IP / XFF) for Alchemy auth/world/assets"
    ]
  end

  def application do
    [
      extra_applications: [:logger]
    ]
  end

  defp elixirc_paths(_), do: ["lib"]

  defp deps do
    [
      {:plug, "~> 1.16"},
      {:remote_ip, "~> 1.2"},
      {:ex_doc, "~> 0.34", only: :dev, runtime: false}
    ]
  end

  defp docs do
    [
      main: "readme",
      extras: ["README.md"],
      source_url: "https://github.com/FRICK-ELDY/alchemy",
      source_url_pattern:
        "https://github.com/FRICK-ELDY/alchemy/blob/main/shared/alchemy_client_ip/%{path}#L%{line}"
    ]
  end

  defp package do
    [
      licenses: ["MPL-2.0"],
      links: %{"GitHub" => "https://github.com/FRICK-ELDY/alchemy"}
    ]
  end
end
