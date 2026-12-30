defmodule Assets.Vcs.Cert do
  @moduledoc """
  VcsCert — Origin Certificate v2 (x00ca / draft §11.4).

  Canonical messages:

      `v2|commit|{commit_hash}|{author_sub}|{issued_at_ms}|{kid}`
      `v2|release|{repo_id}|{tag_name}|{commit_hash}|{signer_sub}|{issued_at_ms}|{kid}`

  ## Flow (TX-outside prepare → TX-inside materialize)

  Binding checks are intentional fail-closed at both stages. Public `issue_*`
  also checks Commit/tag/owner before prepare.

  ```mermaid
  sequenceDiagram
    participant Caller
    participant Cert
    participant DB
    Caller->>Cert: prepare_unless_present
    alt rowExists
      Cert->>DB: get existing row
      Cert-->>Caller: existing or cert_conflict
    else firstIssue
      Cert-->>Caller: signed attrs no DB write
    end
    Caller->>DB: begin TX writes
    Caller->>Cert: insert_prepared
    Cert->>DB: recheck author or owner plus tag
    alt alreadyExisting
      Cert-->>Caller: same row
    else newAttrs
      Cert->>DB: insert or get unique
      Cert-->>Caller: cert row
    end
  ```

  Guarantees:
  - Authorship / Release issue+verify fail-closed; private key never logged.
  - `load_signing_key!/0` loads the Ed25519 key file at boot and derives the public key
    from it (s-1203; see `Assets.Vcs.Cert.SigningKey`).
  - Authorship subject must equal `Commit.author_sub`; at most one row per commit_hash
    (re-issue returns the existing row; subject/`target_id` mismatch → `:cert_conflict`).
  - Release subject must equal `VcsRepo.owner_sub`; tag must exist and match commit_hash;
    at most one row per `(repo_id, tag_name)`.
  - Offline verify: message + signature + **caller-supplied** Ed25519 public key
    (Base64). When `pub_key_b64` is omitted, the current `:cert_signing_pub_key` is used.

  Non-guarantees / kid contract:
  - v1 compatibility; CA chain; HTTP export; multi-key JWKS / automated rotation.
  - `kid` is bound into the signed message for bookkeeping. Verify paths do **not**
    look up historical keys by `kid` — after rotation, pass the matching public key
    to `verify_offline_*`, or keep the issuing key configured as current for `verify/1`.
  """

  use Ecto.Schema
  import Ecto.Changeset
  import Ecto.Query, only: [from: 2]

  alias Assets.Repo

  @cert_kind_values ~w(commit release)
  @message_version "v2"
  @default_kid "default"

  @primary_key {:cert_id, :string, autogenerate: false}
  @foreign_key_type :string

  schema "vcs_certs" do
    field :subject_sub, :string
    field :cert_kind, :string
    field :target_id, :string
    field :repo_id, :string
    field :tag_name, :string
    field :issued_at_ms, :integer
    field :kid, :string
    field :message_version, :string
    field :target_hash, :string
    field :signature, :string

    timestamps(type: :utc_datetime_usec, updated_at: false)
  end

  def changeset(cert, attrs) do
    cert
    |> cast(attrs, [
      :cert_id,
      :subject_sub,
      :cert_kind,
      :target_id,
      :repo_id,
      :tag_name,
      :issued_at_ms,
      :kid,
      :message_version,
      :target_hash,
      :signature
    ])
    |> validate_required([
      :cert_id,
      :subject_sub,
      :cert_kind,
      :target_id,
      :issued_at_ms,
      :kid,
      :message_version,
      :target_hash,
      :signature
    ])
    |> validate_inclusion(:cert_kind, @cert_kind_values)
    |> validate_release_fields()
    |> unique_constraint(:target_id, name: :vcs_certs_authorship_commit_index)
    |> unique_constraint([:repo_id, :tag_name], name: :vcs_certs_release_repo_tag_index)
  end

  defp validate_release_fields(changeset) do
    case get_field(changeset, :cert_kind) do
      "release" ->
        changeset
        |> validate_required([:repo_id, :tag_name])

      _ ->
        changeset
    end
  end

  @type t :: %__MODULE__{}
  @type signed_attrs :: %{
          cert_id: String.t(),
          subject_sub: String.t(),
          cert_kind: String.t(),
          target_id: String.t(),
          repo_id: String.t() | nil,
          tag_name: String.t() | nil,
          issued_at_ms: non_neg_integer(),
          kid: String.t(),
          message_version: String.t(),
          target_hash: String.t(),
          signature: String.t()
        }

  @doc "Issue (or return existing) Authorship cert. See `Assets.Vcs.Cert.Issuance.issue_authorship/2`."
  @spec issue_authorship(String.t(), String.t()) :: {:ok, t()} | {:error, term()}
  defdelegate issue_authorship(author_sub, commit_hash), to: Assets.Vcs.Cert.Issuance

  @doc "Issue (or return existing) Release cert. See `Assets.Vcs.Cert.Issuance.issue_release/4`."
  @spec issue_release(String.t(), String.t(), String.t(), String.t()) ::
          {:ok, t()} | {:error, term()}
  defdelegate issue_release(signer_sub, repo_id, tag_name, commit_hash),
    to: Assets.Vcs.Cert.Issuance

  @doc false
  @spec prepare_authorship_unless_present(String.t(), String.t()) ::
          {:ok, {:existing, t()} | {:attrs, signed_attrs()}} | {:error, term()}
  defdelegate prepare_authorship_unless_present(author_sub, commit_hash),
    to: Assets.Vcs.Cert.Issuance

  @doc false
  @spec prepare_release_unless_present(String.t(), String.t(), String.t(), String.t()) ::
          {:ok, {:existing, t()} | {:attrs, signed_attrs()}} | {:error, term()}
  defdelegate prepare_release_unless_present(signer_sub, repo_id, tag_name, commit_hash),
    to: Assets.Vcs.Cert.Issuance

  @doc false
  @spec insert_prepared_authorship!({:existing, t()} | {:attrs, signed_attrs()}) :: t()
  defdelegate insert_prepared_authorship!(prepared), to: Assets.Vcs.Cert.Issuance

  @doc false
  @spec insert_prepared_release!({:existing, t()} | {:attrs, signed_attrs()}) :: t()
  defdelegate insert_prepared_release!(prepared), to: Assets.Vcs.Cert.Issuance

  @doc "Verify stored cert by id. See `Assets.Vcs.Cert.Verify.verify/1`."
  @spec verify(String.t()) :: :ok | {:error, :not_found | :tampered}
  defdelegate verify(cert_id), to: Assets.Vcs.Cert.Verify

  @doc "Offline verify Authorship cert. See `Assets.Vcs.Cert.Verify.verify_offline_authorship/6`."
  @spec verify_offline_authorship(
          String.t(),
          String.t(),
          non_neg_integer(),
          String.t(),
          String.t(),
          String.t() | nil
        ) :: :ok | {:error, term()}
  defdelegate verify_offline_authorship(
                commit_hash,
                author_sub,
                issued_at_ms,
                kid,
                signature,
                pub_key_b64 \\ nil
              ),
              to: Assets.Vcs.Cert.Verify

  @doc "Offline verify Release cert. See `Assets.Vcs.Cert.Verify.verify_offline_release/8`."
  @spec verify_offline_release(
          String.t(),
          String.t(),
          String.t(),
          String.t(),
          non_neg_integer(),
          String.t(),
          String.t(),
          String.t() | nil
        ) :: :ok | {:error, term()}
  defdelegate verify_offline_release(
                repo_id,
                tag_name,
                commit_hash,
                signer_sub,
                issued_at_ms,
                kid,
                signature,
                pub_key_b64 \\ nil
              ),
              to: Assets.Vcs.Cert.Verify

  @spec authorship_message(String.t(), String.t(), non_neg_integer(), String.t()) :: binary()
  def authorship_message(commit_hash, author_sub, issued_at_ms, kid) do
    :ok = require_pipe_free!(author_sub)
    :ok = require_pipe_free!(kid)

    Enum.join(
      [@message_version, "commit", commit_hash, author_sub, Integer.to_string(issued_at_ms), kid],
      "|"
    )
  end

  @spec release_message(
          String.t(),
          String.t(),
          String.t(),
          String.t(),
          non_neg_integer(),
          String.t()
        ) :: binary()
  def release_message(repo_id, tag_name, commit_hash, signer_sub, issued_at_ms, kid) do
    :ok = require_pipe_free!(signer_sub)
    :ok = require_pipe_free!(tag_name)
    :ok = require_pipe_free!(repo_id)
    :ok = require_pipe_free!(kid)

    Enum.join(
      [
        @message_version,
        "release",
        repo_id,
        tag_name,
        commit_hash,
        signer_sub,
        Integer.to_string(issued_at_ms),
        kid
      ],
      "|"
    )
  end

  @doc "Load the configured signing key at boot. See `Assets.Vcs.Cert.SigningKey.load!/0`."
  @spec load_signing_key!() :: :ok
  defdelegate load_signing_key!, to: Assets.Vcs.Cert.SigningKey, as: :load!

  @spec install_test_key!() :: :ok
  def install_test_key! do
    unless mix_test_env?() do
      raise "Assets.Vcs.Cert.install_test_key!/0 is only allowed in Mix test"
    end

    {pub, priv} = :crypto.generate_key(:eddsa, :ed25519)
    Application.put_env(:assets, :cert_signing_priv_key, Base.encode64(priv))
    Application.put_env(:assets, :cert_signing_pub_key, Base.encode64(pub))
    Application.put_env(:assets, :cert_signing_kid, @default_kid)
    :ok
  end

  @spec current_kid() :: String.t()
  def current_kid do
    case Application.get_env(:assets, :cert_signing_kid, @default_kid) do
      kid when is_binary(kid) and kid != "" -> kid
      _ -> @default_kid
    end
  end

  @spec get_authorship(String.t()) :: t() | nil
  def get_authorship(commit_hash) when is_binary(commit_hash) do
    Repo.one(
      from(c in __MODULE__,
        where: c.cert_kind == "commit" and c.target_id == ^commit_hash
      )
    )
  end

  @spec get_release(String.t(), String.t()) :: t() | nil
  def get_release(repo_id, tag_name) when is_binary(repo_id) and is_binary(tag_name) do
    Repo.one(
      from(c in __MODULE__,
        where: c.cert_kind == "release" and c.repo_id == ^repo_id and c.tag_name == ^tag_name
      )
    )
  end

  # ---------------------------------------------------------------------------
  # Private
  # ---------------------------------------------------------------------------

  @doc false
  def validate_pipe_free(value, error_atom) when is_binary(value) do
    if String.contains?(value, "|"), do: {:error, error_atom}, else: :ok
  end

  def validate_pipe_free(_, error_atom), do: {:error, error_atom}

  defp require_pipe_free!(value) do
    case validate_pipe_free(value, :invalid) do
      :ok ->
        :ok

      {:error, _} ->
        raise ArgumentError,
              "Origin Cert field must be a binary without \"|\" (pipe field separator)"
    end
  end

  @doc false
  def mix_test_env? do
    Code.ensure_loaded?(Mix) and function_exported?(Mix, :env, 0) and Mix.env() == :test
  end
end
