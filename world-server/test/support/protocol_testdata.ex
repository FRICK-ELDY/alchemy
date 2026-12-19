defmodule World.TestProtocolTestdata do
  @moduledoc """
  Test-only: locates `protocol/testdata/audio` (fixtures live outside `world-server/`, P1-3).

  Guarantees: a missing directory is an explicit `{:error, message}` (callers fail, never skip);
  an explicitly set env directory that is missing never falls back to the relative path.
  Does not guarantee the fixture *contents* (the consuming test verifies those).
  """

  @env_var "ALCHEMY_PROTOCOL_TESTDATA"
  # Repo checkout layout: world-server/test/support → ../../../protocol/testdata.
  @relative_testdata Path.expand("../../../protocol/testdata", __DIR__)

  @doc "Env var naming the `protocol/testdata` directory (Docker CI sets it)."
  def env_var, do: @env_var

  @doc "`audio_dir/2` with the real env var and the repo-relative checkout path."
  def audio_dir, do: audio_dir(System.get_env(@env_var), @relative_testdata)

  @doc "`file_path/3` with the real env var and the repo-relative checkout path."
  @spec file_path(String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def file_path(filename), do: file_path(filename, System.get_env(@env_var), @relative_testdata)

  @doc """
  Resolves `<testdata>/<filename>` with the same fail-explicit rules as `audio_dir/2`.
  """
  @spec file_path(String.t(), String.t() | nil, String.t()) ::
          {:ok, String.t()} | {:error, String.t()}
  def file_path(filename, env_dir, relative_dir) when env_dir in [nil, ""] do
    path = Path.join(relative_dir, filename)

    if File.regular?(path) do
      {:ok, path}
    else
      {:error,
       "protocol testdata not found: #{@env_var} is unset and #{path} does not exist. " <>
         "Set #{@env_var} to the protocol/testdata directory."}
    end
  end

  def file_path(filename, env_dir, _relative_dir) do
    path = Path.join(env_dir, filename)

    if File.regular?(path) do
      {:ok, path}
    else
      {:error, "#{@env_var}=#{env_dir} is set but #{path} is not a file"}
    end
  end

  @doc """
  Resolves `<testdata>/audio`:

    1. `env_dir` when set (non-empty). Set but missing → error, no fall-through.
    2. `relative_dir/audio` otherwise.
    3. neither exists → error naming the path tried and the env var.

  Docker CI mounts `protocol/testdata` read-only at `/protocol/testdata` and sets the env var,
  so a missing mount fails loudly instead of passing via the relative fallback.
  """
  @spec audio_dir(String.t() | nil, String.t()) :: {:ok, String.t()} | {:error, String.t()}
  def audio_dir(env_dir, relative_dir) when env_dir in [nil, ""] do
    audio = Path.join(relative_dir, "audio")

    if File.dir?(audio) do
      {:ok, audio}
    else
      {:error,
       "protocol testdata not found: #{@env_var} is unset and #{audio} does not exist. " <>
         "Set #{@env_var} to the protocol/testdata directory " <>
         "(Docker CI: see the protocol/testdata mount in world-server/docker-compose.yml)."}
    end
  end

  def audio_dir(env_dir, _relative_dir) do
    audio = Path.join(env_dir, "audio")

    if File.dir?(audio) do
      {:ok, audio}
    else
      {:error, "#{@env_var}=#{env_dir} is set but #{audio} is not a directory"}
    end
  end
end
