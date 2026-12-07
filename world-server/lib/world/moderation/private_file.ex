defmodule World.Moderation.PrivateFile do
  @moduledoc """
  x0153: write a **new** file that is owner-only from its first byte.

  Guarantees: the file is created exclusively (an existing path is never overwritten), its mode
  is set to `0o600` **before** any content is written (no window with the default umask), and a
  failed write leaves no file behind. `ensure_private_dir/1` creates a missing directory
  (and parents) with `0o700` on the leaf; an existing directory is left untouched.

  Non-guarantees: durability across crashes (no fsync), ACLs on filesystems that ignore POSIX
  modes (Windows applies only the read-only bit).
  """

  @spec write_new(Path.t(), iodata()) :: :ok | {:error, File.posix() | term()}
  def write_new(path, bytes) do
    case File.open(path, [:write, :binary, :exclusive]) do
      {:ok, io} ->
        result =
          with :ok <- File.chmod(path, 0o600), do: IO.binwrite(io, bytes)

        _ = File.close(io)

        case result do
          :ok ->
            :ok

          {:error, _} = error ->
            _ = File.rm(path)
            error
        end

      {:error, _} = error ->
        error
    end
  end

  @spec ensure_private_dir(Path.t()) :: :ok | {:error, File.posix()}
  def ensure_private_dir(dir) do
    if File.dir?(dir) do
      :ok
    else
      with :ok <- File.mkdir_p(dir) do
        _ = File.chmod(dir, 0o700)
        :ok
      end
    end
  end
end
