defmodule World.MixProject do
  use Mix.Project

  def project do
    [
      app: :world,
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
      mod: {World.Application, []},
      extra_applications: [:logger, :runtime_tools]
    ]
  end

  defp elixirc_paths(:test), do: ["lib", "test/support"]
  defp elixirc_paths(_), do: ["lib"]

  defp deps do
    [
      {:phoenix, "~> 1.8.8"},
      {:phoenix_ecto, "~> 4.5"},
      {:ecto_sql, "~> 3.13"},
      {:ecto_sqlite3, "~> 0.17"},
      {:bandit, "~> 1.14"},
      {:jason, "~> 1.2"},
      {:alchemy_auth_client, path: "../shared/alchemy_auth_client"},
      {:alchemy_client_ip, path: "../shared/alchemy_client_ip"},
      {:alchemy_rate_limit, path: "../shared/alchemy_rate_limit"},
      {:joken, "~> 2.6"},
      {:jose, "~> 1.11.13"},
      {:req, "~> 0.5"},
      {:remote_ip, "~> 1.2"},
      {:telemetry_metrics, "~> 1.0"},
      {:telemetry_poller, "~> 1.0"},
      # 3.43.0+: hex.audit (EEF-CVE-2026-133554 / 147785 / 140865 / 147603 / 154312; prior 149518 / 141127 / 135701 / 126333 / 137159)
      {:ash, "~> 3.43"},
      # 0.9.1+: hex.audit (EEF-CVE-2026-128360 tenant aggregate leak)
      {:ash_sql, "~> 0.9.1"},
      {:ash_sqlite, "~> 0.2"},
      {:zenohex, "~> 0.10.1"},
      {:credo, "~> 1.7", only: [:dev, :test], runtime: false},
      {:ex_doc, "~> 0.34", only: :dev, runtime: false}
    ]
  end

  # HexDocs 形式の開発者向け HTML（`mix docs`）。成果物は doc/ に出力される。
  # 保証・非保証は各モジュールの @moduledoc に記載し、ここではサイドバーの分類のみを定義する。
  defp docs do
    [
      main: "readme",
      extras: ["README.md"],
      source_url: "https://github.com/FRICK-ELDY/alchemy",
      source_url_pattern:
        "https://github.com/FRICK-ELDY/alchemy/blob/main/world-server/%{path}#L%{line}",
      nest_modules_by_prefix: [World.Rooms, World.Moderation, World.Verifier],
      groups_for_modules: [
        Rooms: [~r/^World\.Rooms/],
        Verifier: [~r/^World\.Verifier/],
        Moderation: [~r/^World\.Moderation/],
        "Web / Controllers": [~r/^WorldWeb\.[A-Za-z]+Controller$/],
        "Web / Plugs": [~r/^WorldWeb\.Plugs/],
        "Mix tasks": [~r/^Mix\.Tasks\./]
      ]
    ]
  end

  defp releases do
    [
      world: [
        include_executables_for: [:unix],
        applications: [runtime_tools: :permanent]
      ]
    ]
  end

  defp aliases do
    [
      setup: ["deps.get", "ash.setup"],
      test: ["ash.setup --quiet", "test"],
      precommit: [
        "compile --warnings-as-errors",
        "format",
        "credo --strict",
        "test"
      ]
    ]
  end
end
