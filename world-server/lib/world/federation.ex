defmodule World.Federation do
  @moduledoc """
  Exhibit Federation facade (B->A exhibit catalog exchange, s-1115) and
  operator-approved external Assets authority distribution (s-1116).

  Guarantees:
  - Explicit operator-managed peer ledger (`World.Federation.Ledger`) with all flags OFF by default.
  - B-side minimal exhibit export (`World.Federation.ExhibitExport`) strictly limited to
    `public` + `all_ages` + `allow_federated_exhibit == true` rooms.
  - A-side background fetcher (`World.Federation.Fetcher`) and independent ETS cache
    (`World.Federation.ExhibitCache`) that never blocks `/api/v1/rooms` or pollutes `rooms`.
  - Unilateral immediate stop on A-side (`suspend_peer/1`, `receive_exhibits: false`, or
    `allow_external_assets: false`). Startup seeding and flags omitted from `upsert_peer/1` never
    undo it, and only `resume_peer/1` or `set_flags/2` clears `suspended` (s-1186).
  - Fail-closed public DNS authority allowlist distribution (`list_allowed_asset_authorities/0`)
    rejecting private networks, IP literals, ports, and reserved TLDs at both registration
    and distribution time.

  Non-guarantees:
  - Cross-operator identity / OIDC / external JWT acceptance (P2+ scope).
  - Automatic discovery (WebFinger), Zenoh bridging, or arbitrary user-supplied URL fetching.
  """

  alias World.Federation.ExhibitCache
  alias World.Federation.ExhibitExport
  alias World.Federation.Fetcher
  alias World.Federation.Ledger

  defdelegate list_peers(), to: Ledger
  defdelegate list_receivable_peers(), to: Ledger
  defdelegate list_allowed_asset_authorities(), to: Ledger
  defdelegate get_peer(operator_id), to: Ledger
  defdelegate upsert_peer(attrs), to: Ledger
  defdelegate set_flags(operator_id, flags), to: Ledger
  defdelegate suspend_peer(operator_id), to: Ledger
  defdelegate resume_peer(operator_id), to: Ledger
  defdelegate delete_peer(operator_id), to: Ledger
  defdelegate authenticate_inbound_peer(operator_id, token), to: Ledger

  defdelegate build_export_payload(now \\ DateTime.utc_now()), to: ExhibitExport
  defdelegate fetch_peer(peer, opts \\ []), to: Fetcher
  defdelegate fetch_all_now(opts \\ []), to: Fetcher

  @doc """
  Lists active (non-expired) federated exhibits for A-side clients, filtered by currently
  receivable (non-suspended, `receive_exhibits == true`) peers in the ledger.
  """
  @spec list_active_exhibits(DateTime.t()) :: [ExhibitCache.exhibit()]
  def list_active_exhibits(now \\ DateTime.utc_now()) do
    allowed_ids = Ledger.receivable_operator_ids()
    ExhibitCache.list_active_exhibits(allowed_ids, now)
  end
end
