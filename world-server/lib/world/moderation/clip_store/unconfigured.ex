defmodule World.Moderation.ClipStore.Unconfigured do
  @moduledoc """
  x0153: fail-closed `ClipStore` used when no backend is configured (prod without R2 settings).
  Audio-less reports still work; reports carrying a clip are refused (503) rather than written
  somewhere unreviewed.
  """
  @behaviour World.Moderation.ClipStore

  @impl true
  def put(_key, _bytes), do: {:error, :not_configured}

  @impl true
  def get(_key), do: {:error, :not_configured}

  @impl true
  def delete(_key), do: {:error, :not_configured}
end
