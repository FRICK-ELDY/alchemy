defmodule World.Moderation.ClipStore.Local do
  @moduledoc """
  x0153: `ClipStore` on a local, isolated directory (`config :world, :voice_report_clip_dir`).

  Guarantees: files are written to a unique `.part-N` sibling (owner-only `0o600` from the first
  byte, `World.Moderation.PrivateFile`) and renamed into place (a reader never sees a half-written
  clip; concurrent puts of one key do not share a part file); a missing directory is created
  `0o700`; `delete/1` also removes leftover `.part-*` files.

  Non-guarantees: encryption at rest, cross-process locking, durability across fsync loss
  (dev / test backend; prod uses R2).
  """
  @behaviour World.Moderation.ClipStore

  alias World.Moderation.PrivateFile

  @impl true
  def put(key, bytes) do
    path = path(key)
    # Unique sibling per call: concurrent puts of one key never share (or clobber) a `.part`.
    part = path <> ".part-" <> Integer.to_string(System.unique_integer([:positive]))

    with :ok <- PrivateFile.ensure_private_dir(dir()),
         :ok <- PrivateFile.write_new(part, bytes),
         :ok <- File.rename(part, path) do
      :ok
    else
      {:error, reason} ->
        _ = File.rm(part)
        {:error, {:backend, reason}}
    end
  end

  @impl true
  def get(key) do
    case File.read(path(key)) do
      {:ok, bytes} -> {:ok, bytes}
      {:error, :enoent} -> {:error, :not_found}
      {:error, reason} -> {:error, {:backend, reason}}
    end
  end

  @impl true
  def delete(key) do
    path = path(key)
    remove_parts(path)

    case File.rm(path) do
      :ok -> :ok
      {:error, :enoent} -> :ok
      {:error, reason} -> {:error, {:backend, reason}}
    end
  end

  @doc false
  def dir do
    :world
    |> Application.get_env(:voice_report_clip_dir, "priv/data/voice_report_clips")
    |> Path.expand()
  end

  # Keys are validated by the facade; the flat basename keeps every object inside `dir/0`.
  defp path(key), do: Path.join(dir(), Path.basename(key))

  # Leftover `<key>.part-N` files of a crashed / failed put (plain prefix match, no globbing).
  defp remove_parts(path) do
    prefix = Path.basename(path) <> ".part-"

    case File.ls(Path.dirname(path)) do
      {:ok, names} ->
        for name <- names, String.starts_with?(name, prefix), do: File.rm(Path.join(dir(), name))

        :ok

      {:error, _} ->
        :ok
    end
  end
end
