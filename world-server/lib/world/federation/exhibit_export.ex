defmodule World.Federation.ExhibitExport do
  @moduledoc """
  B-side minimal federated exhibit export builder (s-1115).

  Guarantees:
  - Exports **only** rooms where `visibility == "public"` AND `content_rating == "all_ages"`
    AND `allow_federated_exhibit == true` (fail-closed exclusion of private, social, LAN,
    adult-rated, and non-consented rooms).
  - Caps exported items at 20 exhibits (`@max_exhibits_per_operator`).
  - Emits strictly the minimal 8 fields per exhibit:
    `operator_id`, `operator_name`, `exhibit_id`, `title` (sanitized, <= 64 chars),
    `entry_endpoint` (validated origin), `content_rating` (`"all_ages"`),
    `updated_at`, and `expires_at` (TTL <= 5 minutes).
  - Never includes `owner_sub`, participant lists, `active_host_sub`, `room_key`,
    `wire_cap`, `scene`, `thumbnail_uri`, `description`, `denied_subs`, or arbitrary URLs.

  Non-guarantees:
  - Room admission authorization (visiting users must still authenticate on site B).
  - Real-time host liveness guarantee.
  """

  import Ecto.Query, only: [from: 2]

  alias World.Federation.Endpoint
  alias World.Operator
  alias World.Repo
  alias World.Rooms.CatalogPreview
  alias World.Rooms.Room

  @schema_version "alchemy-exhibit-v1"
  @max_exhibits_per_operator 20
  @max_ttl_seconds 300
  @default_ttl_seconds 300
  @max_title_chars 64

  @doc "Schema identifier included in exhibit export payloads."
  @spec schema_version() :: String.t()
  def schema_version, do: @schema_version

  @doc "Maximum exhibits exported per operator."
  @spec max_exhibits() :: pos_integer()
  def max_exhibits, do: @max_exhibits_per_operator

  @doc "Maximum allowed TTL in seconds (5 minutes)."
  @spec max_ttl_seconds() :: pos_integer()
  def max_ttl_seconds, do: @max_ttl_seconds

  @doc """
  Builds the B-side exhibit export payload for an authenticated, publish-enabled peer.

  Returns `{:error, :operator_unconfigured}` if this world-server has no `World.Operator`
  identity configured, or `{:error, :entry_endpoint_unconfigured}` if no valid public
  `entry_endpoint` can be resolved.
  """
  @spec build_export_payload(DateTime.t()) ::
          {:ok, map()} | {:error, :operator_unconfigured | :entry_endpoint_unconfigured}
  def build_export_payload(now \\ DateTime.utc_now()) do
    with {:ok, op} <- fetch_operator(),
         {:ok, entry_endpoint} <- resolve_entry_endpoint(op) do
      now_sec = DateTime.truncate(now, :second)
      ttl = effective_ttl_seconds()
      expires_dt = DateTime.add(now_sec, ttl, :second)
      expires_iso = DateTime.to_iso8601(expires_dt)

      exhibits =
        list_exportable_rooms()
        |> Enum.map(fn room ->
          build_exhibit_item(room, op, entry_endpoint, expires_iso, now_sec)
        end)

      {:ok,
       %{
         schema: @schema_version,
         operator_id: op.operator_id,
         operator_name: op.display_name,
         issued_at: DateTime.to_iso8601(now_sec),
         expires_at: expires_iso,
         exhibits: exhibits
       }}
    end
  end

  defp fetch_operator do
    case Operator.info() do
      %{operator_id: id, display_name: name, handle_domain: domain}
      when is_binary(id) and is_binary(name) and is_binary(domain) ->
        {:ok, %{operator_id: id, display_name: name, handle_domain: domain}}

      _ ->
        {:error, :operator_unconfigured}
    end
  end

  defp resolve_entry_endpoint(%{handle_domain: domain}) do
    configured = Application.get_env(:world, :federation_public_entry_endpoint)

    candidate =
      case configured do
        url when is_binary(url) and url != "" -> String.trim(url)
        _ -> "https://#{domain}"
      end

    case Endpoint.validate_url(candidate, allow_path: false) do
      {:ok, normalized} -> {:ok, normalized}
      {:error, :invalid_endpoint} -> {:error, :entry_endpoint_unconfigured}
    end
  end

  defp effective_ttl_seconds do
    case Application.get_env(:world, :federation_exhibit_ttl_seconds, @default_ttl_seconds) do
      sec when is_integer(sec) and sec > 0 -> min(sec, @max_ttl_seconds)
      _ -> @default_ttl_seconds
    end
  end

  defp list_exportable_rooms do
    Repo.all(
      from r in Room,
        where:
          r.visibility == "public" and
            r.content_rating == "all_ages" and
            r.allow_federated_exhibit == true,
        order_by: [desc: r.updated_at, asc: r.room_id],
        limit: ^@max_exhibits_per_operator,
        select: %{
          room_id: r.room_id,
          display_name: r.display_name,
          updated_at: r.updated_at
        }
    )
  end

  defp build_exhibit_item(room, op, entry_endpoint, expires_iso, fallback_now) do
    raw_title =
      case room.display_name do
        name when is_binary(name) and name != "" -> name
        _ -> room.room_id
      end

    title =
      CatalogPreview.sanitize_for_catalog(raw_title, @max_title_chars) ||
        CatalogPreview.sanitize_for_catalog(room.room_id, @max_title_chars) ||
        "Exhibit"

    updated_dt =
      case room.updated_at do
        %DateTime{} = dt -> DateTime.truncate(dt, :second)
        _ -> fallback_now
      end

    %{
      operator_id: op.operator_id,
      operator_name: op.display_name,
      exhibit_id: room.room_id,
      title: title,
      entry_endpoint: entry_endpoint,
      content_rating: "all_ages",
      updated_at: DateTime.to_iso8601(updated_dt),
      expires_at: expires_iso
    }
  end
end
