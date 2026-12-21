defmodule World.TestWebGuestStaticDir do
  @moduledoc """
  Test-only: locates `client/web-guest/static/public` (assets live outside `world-server/`, s-943).

  Guarantees: a missing directory is an explicit `{:error, message}` (callers fail, never skip);
  an explicitly set env directory that is missing never falls back to the relative path.
  Does not guarantee the directory *contents* or CSP parity (the consuming test verifies those).
  """

  @env_var "ALCHEMY_WEB_GUEST_STATIC_DIR"
  # Repo checkout layout: world-server/test/support → ../../../client/web-guest/static/public.
  @relative_dir Path.expand("../../../client/web-guest/static/public", __DIR__)

  @doc "Env var naming the `client/web-guest/static/public` directory (Docker CI sets it)."
  @spec env_var() :: String.t()
  def env_var, do: @env_var

  @doc "`resolve/2` with the real env var and the repo-relative checkout path."
  @spec resolve() :: {:ok, String.t()} | {:error, String.t()}
  def resolve, do: resolve(System.get_env(@env_var), @relative_dir)

  @doc """
  Resolves `client/web-guest/static/public`:

    1. `env_dir` when set (non-empty). Set but missing → error, no fall-through.
    2. `relative_dir` otherwise.
    3. neither exists → error naming the path tried and the env var.

  Docker CI mounts `client/web-guest/static/public` read-only at `/client/web-guest/static/public`
  and sets the env var, so a missing mount fails loudly instead of passing via the relative fallback.
  """
  @spec resolve(String.t() | nil, String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def resolve(env_dir, relative_dir) when env_dir in [nil, ""] do
    expanded = Path.expand(relative_dir)

    if File.dir?(expanded) do
      {:ok, expanded}
    else
      {:error,
       "web guest static dir not found: #{@env_var} is unset and #{expanded} does not exist. " <>
         "Set #{@env_var} to the client/web-guest/static/public directory " <>
         "(Docker CI: see the client/web-guest/static/public mount in world-server/docker-compose.yml)."}
    end
  end

  def resolve(env_dir, _relative_dir) do
    expanded = Path.expand(env_dir)

    if File.dir?(expanded) do
      {:ok, expanded}
    else
      {:error, "#{@env_var}=#{env_dir} is set but #{expanded} is not a directory"}
    end
  end
end
