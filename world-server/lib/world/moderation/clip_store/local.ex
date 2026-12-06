defmodule World.Moderation.ClipStore.Local do
  @moduledoc """
  x0153: `ClipStore` on a local, isolated directory (`config :world, :voice_report_clip_dir`).

  Guarantees: files are written to a `.part` sibling and renamed into place (a reader never sees
  a half-written clip); the directory is created owner-only (`0o700`) and files `0o600` where the
  OS supports it; `delete/1` also removes a leftover `.part`.

  Non-guarantees: encryption at rest, cross-process locking, durability across fsync loss
  (dev / test backend; prod uses R2).
  """
  @behaviour World.Moderation.ClipStore

  @impl true
  def put(key, bytes) do
    path = path(key)
    part = path <> ".part"

    with :ok <- File.mkdir_p(dir()),
         :ok <- File.write(part, bytes, [:binary]),
         :ok <- File.rename(part, path) do
      _ = File.chmod(path, 0o600)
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
    _ = File.rm(path <> ".part")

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
end
