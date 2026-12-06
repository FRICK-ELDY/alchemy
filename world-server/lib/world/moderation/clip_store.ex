defmodule World.Moderation.ClipStore do
  @moduledoc """
  x0153: moderation-only quarantine storage for reported voice clips (`VoiceReportClip` bytes).

  Guarantees:

  - Fully separate from the public `assets-server` CAS: no shared bucket / directory / key
    space, no public URL, no retrieval route in HTTP. Only the internal operator path
    (`World.Moderation.VoiceReports.fetch_clip/2`, `mix world.voice_report.fetch`) reads it.
  - Keys are closed-form `voice_reports/<report uuid>.bin` (`key_for/1`); anything else is
    rejected before the backend sees it (no traversal / arbitrary object names).
  - `put/2` is all-or-nothing from the caller's view (`:ok` only after the object is durable in
    the backend); `delete/1` is idempotent (an absent object is `:ok`).
  - Backends: `World.Moderation.ClipStore.Local` (dev / test: isolated local directory) and
    `World.Moderation.ClipStore.R2` (prod: private R2 bucket via `:req` + `:crypto` SigV4, no new
    dependency). Selected by `config :world, :voice_report_clip_store`. Prod without R2 settings
    uses `World.Moderation.ClipStore.Unconfigured` (every call fails closed).

  Non-guarantees: that the backend encrypts at rest or enforces least-privilege credentials
  (an operator checklist item — see `trust-boundary.md`); end-to-end confidentiality against
  the operator (the verifier reads the clip, so this is **not** E2EE); durability beyond the
  backend's own; cross-backend migration.
  """

  @type key :: String.t()
  @type error :: :not_found | :not_configured | :invalid_key | {:backend, term()}

  @callback put(key(), binary()) :: :ok | {:error, error()}
  @callback get(key()) :: {:ok, binary()} | {:error, error()}
  @callback delete(key()) :: :ok | {:error, error()}

  @key_regex ~r/\Avoice_reports\/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.bin\z/

  @doc "Object key for a report id (a lowercase UUID)."
  @spec key_for(String.t()) :: key()
  def key_for(report_id) when is_binary(report_id), do: "voice_reports/#{report_id}.bin"

  @spec valid_key?(term()) :: boolean()
  def valid_key?(key) when is_binary(key), do: Regex.match?(@key_regex, key)
  def valid_key?(_), do: false

  @doc "Configured backend module."
  @spec impl() :: module()
  def impl, do: Application.get_env(:world, :voice_report_clip_store, __MODULE__.Local)

  @spec put(key(), binary()) :: :ok | {:error, error()}
  def put(key, bytes) when is_binary(bytes) do
    if valid_key?(key), do: impl().put(key, bytes), else: {:error, :invalid_key}
  end

  @spec get(key()) :: {:ok, binary()} | {:error, error()}
  def get(key) do
    if valid_key?(key), do: impl().get(key), else: {:error, :invalid_key}
  end

  @spec delete(key()) :: :ok | {:error, error()}
  def delete(key) do
    if valid_key?(key), do: impl().delete(key), else: {:error, :invalid_key}
  end
end
