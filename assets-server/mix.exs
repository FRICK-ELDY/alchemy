defmodule Assets.MixProject do
  use Mix.Project

  def project do
    [
      app: :assets,
      version: "0.1.0",
      elixir: "~> 1.19",
      elixirc_paths: elixirc_paths(Mix.env()),
      start_permanent: Mix.env() == :prod,
      releases: releases(),
      aliases: aliases(),
      deps: deps(),
      docs: docs(),
      package: [
        licenses: ["MPL-2.0"]
      ]
    ]
  end

  def application do
    [
      mod: {Assets.Application, []},
      extra_applications: [:logger, :runtime_tools]
    ]
  end

  defp elixirc_paths(:test), do: ["lib", "test/support"]
  defp elixirc_paths(_), do: ["lib"]

  defp deps do
    [
      {:phoenix, "~> 1.8.8"},
      {:bandit, "~> 1.14"},
      {:jason, "~> 1.2"},
      {:ecto_sql, "~> 3.12"},
      {:ecto_sqlite3, "~> 0.17"},
      {:alchemy_auth_client, path: "../shared/alchemy_auth_client"},
      {:alchemy_client_ip, path: "../shared/alchemy_client_ip"},
      {:alchemy_rate_limit, path: "../shared/alchemy_rate_limit"},
      {:joken, "~> 2.6"},
      {:jose, "~> 1.11.13"},
      {:req, "~> 0.5"},
      {:ex_aws, "~> 2.8"},
      {:ex_aws_s3, "~> 2.6"},
      {:sweet_xml, "~> 0.7"},
      {:telemetry_metrics, "~> 1.0"},
      {:telemetry_poller, "~> 1.0"},
      {:credo, "~> 1.7", only: [:dev, :test], runtime: false},
      {:ex_doc, "~> 0.34", only: :dev, runtime: false}
    ]
  end

  defp docs do
    [
      main: "readme",
      extras: ["README.md"],
      source_url: "https://github.com/FRICK-ELDY/alchemy",
      source_url_pattern:
        "https://github.com/FRICK-ELDY/alchemy/blob/main/assets-server/%{path}#L%{line}",
      nest_modules_by_prefix: [
        Assets.Vcs,
        Assets.Quarantine,
        Assets.Blobs,
        Assets.Drive,
        Assets.Cas,
        AssetsWeb
      ],
      groups_for_modules: [
        VCS: [~r/^Assets\.Vcs/],
        Quarantine: [~r/^Assets\.Quarantine/],
        "Blobs / CAS": [~r/^Assets\.(Blobs|Cas)/],
        Drive: [~r/^Assets\.Drive/],
        "Web / Controllers": [~r/^AssetsWeb\.[A-Za-z]+Controller$/],
        "Web / Plugs": [~r/^AssetsWeb\.Plugs/]
      ]
    ]
  end

  defp releases do
    [
      assets: [
        include_executables_for: [:unix],
        applications: [runtime_tools: :permanent]
      ]
    ]
  end

  defp aliases do
    [
      setup: ["deps.get", "ecto.setup"],
      "ecto.setup": ["ecto.create", "ecto.migrate"],
      "ecto.reset": ["ecto.drop", "ecto.setup"],
      test: ["ecto.create --quiet", "ecto.migrate --quiet", "test"],
      precommit: [
        "compile --warnings-as-errors",
        "format",
        "credo --strict",
        "test"
      ]
    ]
  end
end
