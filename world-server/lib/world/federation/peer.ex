defmodule World.Federation.Peer do
  @moduledoc """
  Explicit operator-registered federation peer ledger row (`federation_peers`, s-1115).

  Guarantees:
  - Every peer is manually registered by the operator; all capability flags
    (`receive_exhibits`, `publish_exhibits`, `suspended`) default to `false`.
  - Dedicated federation S2S credentials (`outbound_token`, `inbound_token_hash`)
    are marked `redact: true`: `inspect/1` omits them from the struct and shows
    `**redacted**` for them in the changes of a changeset, valid or not.
  - `inbound_token` is never stored in plaintext; only its lowercase SHA-256 hex
    digest (`inbound_token_hash`) is persisted.

  Non-guarantees:
  - Automatic discovery (WebFinger / `.well-known`), transitive trust, or
    OIDC / cross-operator user identity verification.
  - Secrecy when inspecting raw attrs before `changeset/2`, or values read directly
    from a struct or changeset (e.g. `changeset.changes`, `changeset.params`,
    `inspect(term, structs: false)`).
  - Encryption of `outbound_token` at rest, or redaction of Ecto telemetry params.
  """

  use Ecto.Schema
  import Ecto.Changeset

  alias World.Federation.AssetAuthority
  alias World.Federation.Endpoint
  alias World.Rooms.CatalogPreview

  # Ecto derives `Inspect` for the struct from the `redact: true` fields below; an explicit
  # `@derive Inspect` here would replace that and could drift from the field list.
  @primary_key {:operator_id, :string, autogenerate: false}
  schema "federation_peers" do
    field :display_name, :string
    field :exhibit_endpoint, :string
    field :entry_endpoint, :string
    field :asset_authority, :string
    field :receive_exhibits, :boolean, default: false
    field :publish_exhibits, :boolean, default: false
    field :allow_external_assets, :boolean, default: false
    field :suspended, :boolean, default: false
    field :outbound_token, :string, redact: true
    field :inbound_token_hash, :string, redact: true

    timestamps(type: :utc_datetime)
  end

  @type t :: %__MODULE__{
          operator_id: String.t(),
          display_name: String.t(),
          exhibit_endpoint: String.t(),
          entry_endpoint: String.t(),
          asset_authority: String.t() | nil,
          receive_exhibits: boolean(),
          publish_exhibits: boolean(),
          allow_external_assets: boolean(),
          suspended: boolean(),
          outbound_token: String.t() | nil,
          inbound_token_hash: String.t() | nil,
          inserted_at: DateTime.t() | nil,
          updated_at: DateTime.t() | nil
        }

  @max_token_bytes 512

  @doc """
  Hashes an inbound federation S2S token as lowercase SHA-256 hex (64 chars).
  """
  @spec hash_token(String.t()) :: String.t()
  def hash_token(token) when is_binary(token) do
    :crypto.hash(:sha256, token)
    |> Base.encode16(case: :lower)
  end

  @doc """
  Changeset for inserting or updating a federation peer record.

  Accepts optional `:inbound_token` (plaintext input, hashed into `inbound_token_hash`)
  or pre-hashed `:inbound_token_hash` (64 lowercase hex).
  """
  @spec changeset(t(), map()) :: Ecto.Changeset.t()
  def changeset(%__MODULE__{} = peer, attrs) when is_map(attrs) do
    normalized = normalize_token_attrs(attrs)

    peer
    |> cast(normalized, [
      :operator_id,
      :display_name,
      :exhibit_endpoint,
      :entry_endpoint,
      :asset_authority,
      :receive_exhibits,
      :publish_exhibits,
      :allow_external_assets,
      :suspended,
      :outbound_token,
      :inbound_token_hash
    ])
    |> validate_required([
      :operator_id,
      :display_name,
      :exhibit_endpoint,
      :entry_endpoint,
      # Defaults cover omitted flags; this rejects an explicit null before the NOT NULL columns do.
      :receive_exhibits,
      :publish_exhibits,
      :allow_external_assets,
      :suspended
    ])
    |> validate_operator_id()
    |> validate_display_name()
    |> validate_endpoint(:exhibit_endpoint, allow_path: true)
    |> validate_endpoint(:entry_endpoint, allow_path: false)
    |> validate_asset_authority()
    |> validate_outbound_token()
    |> validate_inbound_token_hash()
  end

  defp normalize_token_attrs(attrs) do
    has_string_key = Map.has_key?(attrs, "inbound_token")
    inbound = Map.get(attrs, :inbound_token) || Map.get(attrs, "inbound_token")

    if is_binary(inbound) and String.trim(inbound) != "" do
      trimmed = String.trim(inbound)

      hash_val =
        if byte_size(trimmed) <= @max_token_bytes do
          hash_token(trimmed)
        else
          "invalid_too_long"
        end

      hash_key = if has_string_key, do: "inbound_token_hash", else: :inbound_token_hash

      attrs
      |> Map.delete(:inbound_token)
      |> Map.delete("inbound_token")
      |> Map.put(hash_key, hash_val)
    else
      attrs
    end
  end

  defp validate_operator_id(changeset) do
    case get_field(changeset, :operator_id) do
      id when is_binary(id) ->
        case Ecto.UUID.cast(String.trim(id)) do
          {:ok, uuid} -> put_change(changeset, :operator_id, String.downcase(uuid))
          :error -> add_error(changeset, :operator_id, "must be a valid UUID")
        end

      _ ->
        changeset
    end
  end

  defp validate_display_name(changeset) do
    case get_field(changeset, :display_name) do
      name when is_binary(name) ->
        case CatalogPreview.parse_display_name(name) do
          {:ok, clean} when is_binary(clean) and clean != "" ->
            put_change(changeset, :display_name, clean)

          _ ->
            add_error(changeset, :display_name, "must be a non-empty string (<= 64 chars)")
        end

      _ ->
        changeset
    end
  end

  defp validate_endpoint(changeset, field, opts) do
    case get_field(changeset, field) do
      url when is_binary(url) ->
        case Endpoint.validate_url(url, opts) do
          {:ok, normalized} ->
            put_change(changeset, field, normalized)

          {:error, :invalid_endpoint} ->
            add_error(changeset, field, "is not a valid endpoint URL")
        end

      _ ->
        changeset
    end
  end

  defp validate_asset_authority(changeset) do
    case get_field(changeset, :asset_authority) do
      nil ->
        changeset

      "" ->
        put_change(changeset, :asset_authority, nil)

      raw when is_binary(raw) ->
        put_validated_asset_authority(changeset, String.trim(raw))

      _ ->
        add_error(changeset, :asset_authority, "must be a valid public DNS authority")
    end
  end

  defp put_validated_asset_authority(changeset, ""),
    do: put_change(changeset, :asset_authority, nil)

  defp put_validated_asset_authority(changeset, trimmed) do
    case AssetAuthority.validate(trimmed) do
      {:ok, normalized} ->
        put_change(changeset, :asset_authority, normalized)

      {:error, :invalid_asset_authority} ->
        add_error(changeset, :asset_authority, "must be a valid public DNS authority")
    end
  end

  defp validate_outbound_token(changeset) do
    case get_field(changeset, :outbound_token) do
      nil ->
        changeset

      "" ->
        put_change(changeset, :outbound_token, nil)

      token when is_binary(token) ->
        trimmed = String.trim(token)

        cond do
          trimmed == "" ->
            put_change(changeset, :outbound_token, nil)

          byte_size(trimmed) > @max_token_bytes ->
            add_error(changeset, :outbound_token, "exceeds maximum length")

          true ->
            put_change(changeset, :outbound_token, trimmed)
        end

      _ ->
        add_error(changeset, :outbound_token, "must be a string")
    end
  end

  defp validate_inbound_token_hash(changeset) do
    case get_field(changeset, :inbound_token_hash) do
      nil ->
        changeset

      "" ->
        put_change(changeset, :inbound_token_hash, nil)

      hash when is_binary(hash) ->
        lower = String.downcase(String.trim(hash))

        if Regex.match?(~r/\A[0-9a-f]{64}\z/, lower) do
          put_change(changeset, :inbound_token_hash, lower)
        else
          add_error(changeset, :inbound_token_hash, "must be a 64-char lowercase hex SHA-256")
        end

      _ ->
        add_error(changeset, :inbound_token_hash, "must be a 64-char lowercase hex SHA-256")
    end
  end
end
