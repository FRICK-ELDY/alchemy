defmodule Auth.MixProject do
  use Mix.Project

  def project do
    [
      app: :auth,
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
      ],
      listeners: [Phoenix.CodeReloader]
    ]
  end

  # Configuration for the OTP application.
  #
  # Type `mix help compile.app` for more information.
  def application do
    [
      mod: {Auth.Application, []},
      extra_applications: [:logger, :runtime_tools]
    ]
  end

  def cli do
    [
      preferred_envs: [precommit: :test]
    ]
  end

  # Specifies which paths to compile per environment.
  defp elixirc_paths(:test), do: ["lib", "test/support"]
  defp elixirc_paths(_), do: ["lib"]

  # Specifies your project dependencies.
  #
  # Type `mix help deps` for examples and options.
  defp deps do
    [
      {:phoenix, "~> 1.8.8"},
      {:phoenix_ecto, "~> 4.5"},
      {:ecto_sql, "~> 3.13"},
      {:postgrex, ">= 0.0.0"},
      {:phoenix_live_dashboard, "~> 0.8.3"},
      {:swoosh, "~> 1.16"},
      # Required by Swoosh.Adapters.SMTP (prod MAIL_PROVIDER=smtp); brings :mimemail
      {:gen_smtp, "~> 1.2"},
      {:req, "~> 0.5"},
      {:telemetry_metrics, "~> 1.0"},
      {:telemetry_poller, "~> 1.0"},
      {:gettext, "~> 1.0"},
      {:jason, "~> 1.2"},
      {:dns_cluster, "~> 0.2.0"},
      {:bandit, "~> 1.14"},
      {:alchemy_client_ip, path: "../shared/alchemy_client_ip"},
      {:alchemy_rate_limit, path: "../shared/alchemy_rate_limit"},
      {:remote_ip, "~> 1.2"},
      # 3.43.0+: hex.audit (EEF-CVE-2026-133554 / 147785 / 140865 / 147603 / 154312; prior 149518 / 141127 / 135701 / 126333 / 137159)
      {:ash, "~> 3.43"},
      {:ash_postgres, "~> 2.6"},
      {:argon2_elixir, "~> 4.0"},
      {:joken, "~> 2.6"},
      {:jose, "~> 1.11.13"},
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
        "https://github.com/FRICK-ELDY/alchemy/blob/main/auth-server/%{path}#L%{line}",
      nest_modules_by_prefix: [Auth.Accounts, Auth.Social, Auth.Token, AuthWeb],
      groups_for_modules: [
        Accounts: [~r/^Auth\.Accounts/],
        Social: [~r/^Auth\.Social/],
        Tokens: [~r/^Auth\.Token/],
        "Web / Controllers": [~r/^AuthWeb\.[A-Za-z]+Controller$/],
        "Web / Plugs": [~r/^AuthWeb\.Plugs/]
      ]
    ]
  end

  defp releases do
    [
      auth: [
        include_executables_for: [:unix],
        applications: [runtime_tools: :permanent]
      ]
    ]
  end

  # Aliases are shortcuts or tasks specific to the current project.
  # For example, to install project dependencies and perform other setup tasks, run:
  #
  #     $ mix setup
  #
  # See the documentation for `Mix` for more info on aliases.
  defp aliases do
    [
      setup: ["deps.get", "ash.setup"],
      "ecto.setup": ["ecto.create", "ecto.migrate", "run priv/repo/seeds.exs"],
      "ecto.reset": ["ecto.drop", "ecto.setup"],
      test: ["ash.setup --quiet", "test"],
      precommit: [
        "compile --warnings-as-errors",
        "deps.unlock --unused",
        "format",
        "credo --strict",
        "test"
      ]
    ]
  end
end
