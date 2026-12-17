defmodule Assets.Vcs.Cert.Issuance do
  @moduledoc """
  Authorship and Release certificate issuance, TX-outside preparation, and TX-inside
  idempotent persistence with unique-constraint race recovery (x00ca).

  Guarantees: fail-closed author/owner/tag binding checks at both prepare and insert stages;
  at most one cert per `commit_hash` or `(repo_id, tag_name)` with `:cert_conflict` on mismatch.
  Non-guarantees: online/offline signature verification (handled by `Assets.Vcs.Cert.Verify`).

  Internal implementation unit for `Assets.Vcs.Cert`; external callers should use `Assets.Vcs.Cert`.
  """

  alias Assets.Repo
  alias Assets.Vcs
  alias Assets.Vcs.Cert
  alias Assets.Vcs.Commit
  alias Assets.Vcs.Ref, as: VcsRef
  alias Assets.Vcs.Repo, as: VcsRepo

  @message_version "v2"

  @doc """
  Issue Authorship for an existing commit. `author_sub` must equal `Commit.author_sub`.

  If an Authorship row already exists for the commit_hash, returns that row (idempotent).
  """
  @spec issue_authorship(String.t(), String.t()) :: {:ok, Cert.t()} | {:error, term()}
  def issue_authorship(author_sub, commit_hash)
      when is_binary(author_sub) and is_binary(commit_hash) do
    with :ok <- Cert.validate_pipe_free(author_sub, :invalid_subject_sub),
         {:ok, commit} <- Vcs.get_commit(commit_hash),
         :ok <- assert_author_match(commit, author_sub),
         {:ok, prepared} <- prepare_authorship_unless_present(author_sub, commit_hash) do
      materialize_authorship(prepared)
    end
  end

  def issue_authorship(author_sub, _commit_hash) when not is_binary(author_sub) do
    {:error, :invalid_subject_sub}
  end

  def issue_authorship(_author_sub, _commit_hash), do: {:error, :invalid_commit_hash}

  @doc """
  Issue Release for an existing tag. `signer_sub` must equal repo owner; tag must
  exist and point at `commit_hash`. Idempotent on `(repo_id, tag_name)`.
  """
  @spec issue_release(String.t(), String.t(), String.t(), String.t()) ::
          {:ok, Cert.t()} | {:error, term()}
  def issue_release(signer_sub, repo_id, tag_name, commit_hash)
      when is_binary(signer_sub) and is_binary(repo_id) and is_binary(tag_name) and
             is_binary(commit_hash) do
    with :ok <- Cert.validate_pipe_free(signer_sub, :invalid_subject_sub),
         :ok <- Cert.validate_pipe_free(tag_name, :invalid_tag_name),
         :ok <- Cert.validate_pipe_free(repo_id, :invalid_repo_id),
         {:ok, _commit} <- Vcs.get_commit(commit_hash),
         :ok <- assert_release_binding(signer_sub, repo_id, tag_name, commit_hash),
         {:ok, prepared} <-
           prepare_release_unless_present(signer_sub, repo_id, tag_name, commit_hash) do
      materialize_release(prepared)
    end
  end

  def issue_release(signer_sub, _repo_id, _tag_name, _commit_hash)
      when not is_binary(signer_sub) do
    {:error, :invalid_subject_sub}
  end

  def issue_release(_signer_sub, _repo_id, _tag_name, _commit_hash) do
    {:error, :invalid_release_args}
  end

  @doc false
  @spec prepare_authorship_unless_present(String.t(), String.t()) ::
          {:ok, {:existing, Cert.t()} | {:attrs, Cert.signed_attrs()}} | {:error, term()}
  def prepare_authorship_unless_present(author_sub, commit_hash)
      when is_binary(author_sub) and is_binary(commit_hash) do
    case Cert.get_authorship(commit_hash) do
      %Cert{} = existing ->
        with :ok <- assert_existing_authorship(existing, author_sub, commit_hash) do
          {:ok, {:existing, existing}}
        end

      nil ->
        with {:ok, attrs} <- sign_authorship(author_sub, commit_hash) do
          {:ok, {:attrs, attrs}}
        end
    end
  end

  @doc false
  @spec prepare_release_unless_present(String.t(), String.t(), String.t(), String.t()) ::
          {:ok, {:existing, Cert.t()} | {:attrs, Cert.signed_attrs()}} | {:error, term()}
  def prepare_release_unless_present(signer_sub, repo_id, tag_name, commit_hash)
      when is_binary(signer_sub) and is_binary(repo_id) and is_binary(tag_name) and
             is_binary(commit_hash) do
    case Cert.get_release(repo_id, tag_name) do
      %Cert{} = existing ->
        with :ok <-
               assert_existing_release(existing, signer_sub, repo_id, tag_name, commit_hash) do
          {:ok, {:existing, existing}}
        end

      nil ->
        with {:ok, attrs} <- sign_release(signer_sub, repo_id, tag_name, commit_hash) do
          {:ok, {:attrs, attrs}}
        end
    end
  end

  @doc false
  @spec insert_prepared_authorship!({:existing, Cert.t()} | {:attrs, Cert.signed_attrs()}) ::
          Cert.t()
  def insert_prepared_authorship!({:existing, %Cert{} = cert}) do
    case recheck_authorship_row(cert) do
      :ok -> cert
      {:error, reason} -> Repo.rollback({:cert_issue_failed, reason})
    end
  end

  def insert_prepared_authorship!({:attrs, attrs}) when is_map(attrs) do
    case insert_authorship_bound(attrs) do
      {:ok, cert} -> cert
      {:error, reason} -> Repo.rollback({:cert_issue_failed, reason})
    end
  end

  @doc false
  @spec insert_prepared_release!({:existing, Cert.t()} | {:attrs, Cert.signed_attrs()}) ::
          Cert.t()
  def insert_prepared_release!({:existing, %Cert{} = cert}) do
    case recheck_release_row(cert) do
      :ok -> cert
      {:error, reason} -> Repo.rollback({:cert_issue_failed, reason})
    end
  end

  def insert_prepared_release!({:attrs, attrs}) when is_map(attrs) do
    case insert_release_bound(attrs) do
      {:ok, cert} -> cert
      {:error, reason} -> Repo.rollback({:cert_issue_failed, reason})
    end
  end

  defp materialize_authorship({:existing, cert}) do
    with :ok <- recheck_authorship_row(cert), do: {:ok, cert}
  end

  defp materialize_authorship({:attrs, attrs}), do: insert_authorship_bound(attrs)

  defp materialize_release({:existing, cert}) do
    with :ok <- recheck_release_row(cert), do: {:ok, cert}
  end

  defp materialize_release({:attrs, attrs}), do: insert_release_bound(attrs)

  defp recheck_authorship_row(%Cert{subject_sub: sub, target_id: hash} = cert) do
    with :ok <- assert_existing_authorship(cert, sub, hash),
         {:ok, commit} <- Vcs.get_commit(hash) do
      assert_author_match(commit, sub)
    end
  end

  defp recheck_release_row(
         %Cert{
           subject_sub: sub,
           repo_id: repo_id,
           tag_name: tag_name,
           target_id: commit_hash
         } = cert
       ) do
    with :ok <- assert_existing_release(cert, sub, repo_id, tag_name, commit_hash),
         {:ok, _commit} <- Vcs.get_commit(commit_hash) do
      assert_release_binding(sub, repo_id, tag_name, commit_hash)
    end
  end

  defp sign_authorship(author_sub, commit_hash) do
    with :ok <- Cert.validate_pipe_free(author_sub, :invalid_subject_sub) do
      issued_at_ms = now_ms()
      kid = Cert.current_kid()
      message = Cert.authorship_message(commit_hash, author_sub, issued_at_ms, kid)
      {:ok, signed_attrs("commit", author_sub, commit_hash, nil, nil, issued_at_ms, kid, message)}
    end
  end

  defp sign_release(signer_sub, repo_id, tag_name, commit_hash) do
    with :ok <- Cert.validate_pipe_free(signer_sub, :invalid_subject_sub),
         :ok <- Cert.validate_pipe_free(tag_name, :invalid_tag_name),
         :ok <- Cert.validate_pipe_free(repo_id, :invalid_repo_id) do
      issued_at_ms = now_ms()
      kid = Cert.current_kid()

      message =
        Cert.release_message(repo_id, tag_name, commit_hash, signer_sub, issued_at_ms, kid)

      {:ok,
       signed_attrs(
         "release",
         signer_sub,
         commit_hash,
         repo_id,
         tag_name,
         issued_at_ms,
         kid,
         message
       )}
    end
  end

  defp insert_authorship_bound(attrs) do
    with :ok <- assert_authorship_attrs(attrs),
         {:ok, commit} <- Vcs.get_commit(attrs.target_id),
         :ok <- assert_author_match(commit, attrs.subject_sub) do
      insert_or_get_authorship(attrs)
    end
  end

  defp insert_release_bound(attrs) do
    with :ok <- assert_release_attrs(attrs),
         {:ok, _commit} <- Vcs.get_commit(attrs.target_id),
         :ok <-
           assert_release_binding(
             attrs.subject_sub,
             attrs.repo_id,
             attrs.tag_name,
             attrs.target_id
           ) do
      insert_or_get_release(attrs)
    end
  end

  defp assert_authorship_attrs(%{cert_kind: "commit", target_id: id, subject_sub: sub})
       when is_binary(id) and is_binary(sub),
       do: :ok

  defp assert_authorship_attrs(_), do: {:error, :invalid_cert_attrs}

  defp assert_release_attrs(%{
         cert_kind: "release",
         target_id: id,
         subject_sub: sub,
         repo_id: repo_id,
         tag_name: tag_name
       })
       when is_binary(id) and is_binary(sub) and is_binary(repo_id) and is_binary(tag_name),
       do: :ok

  defp assert_release_attrs(_), do: {:error, :invalid_cert_attrs}

  defp assert_author_match(%Commit{author_sub: author_sub}, author_sub), do: :ok
  defp assert_author_match(%Commit{}, _author_sub), do: {:error, :author_mismatch}

  defp assert_release_binding(signer_sub, repo_id, tag_name, commit_hash) do
    with {:ok, %VcsRepo{owner_sub: owner_sub}} <- get_repo(repo_id),
         :ok <- assert_owner_match(owner_sub, signer_sub),
         {:ok, %VcsRef{kind: "tag", commit_hash: ^commit_hash}} <-
           fetch_tag(repo_id, tag_name) do
      :ok
    else
      {:ok, %VcsRef{kind: "tag"}} -> {:error, :commit_mismatch}
      {:ok, %VcsRef{}} -> {:error, :not_found}
      {:error, _} = err -> err
    end
  end

  defp assert_owner_match(owner_sub, owner_sub), do: :ok
  defp assert_owner_match(_, _), do: {:error, :owner_mismatch}

  defp assert_existing_authorship(%Cert{} = existing, author_sub, commit_hash) do
    if existing.subject_sub == author_sub and existing.target_id == commit_hash and
         existing.cert_kind == "commit" do
      :ok
    else
      {:error, :cert_conflict}
    end
  end

  defp assert_existing_release(
         %Cert{} = existing,
         signer_sub,
         repo_id,
         tag_name,
         commit_hash
       ) do
    if existing.subject_sub == signer_sub and existing.repo_id == repo_id and
         existing.tag_name == tag_name and existing.target_id == commit_hash and
         existing.cert_kind == "release" do
      :ok
    else
      {:error, :cert_conflict}
    end
  end

  defp get_repo(repo_id) do
    case Repo.get(VcsRepo, repo_id) do
      nil -> {:error, :not_found}
      %VcsRepo{} = repo -> {:ok, repo}
    end
  end

  defp fetch_tag(repo_id, name) do
    case Repo.get_by(VcsRef, repo_id: repo_id, name: name) do
      nil -> {:error, :not_found}
      %VcsRef{} = ref -> {:ok, ref}
    end
  end

  defp insert_or_get_authorship(attrs) do
    case Cert.get_authorship(attrs.target_id) do
      %Cert{} = existing ->
        take_existing_authorship(existing, attrs)

      nil ->
        insert_authorship_row(attrs)
    end
  end

  defp insert_or_get_release(attrs) do
    case Cert.get_release(attrs.repo_id, attrs.tag_name) do
      %Cert{} = existing ->
        take_existing_release(existing, attrs)

      nil ->
        insert_release_row(attrs)
    end
  end

  defp take_existing_authorship(existing, attrs) do
    with :ok <- assert_existing_authorship(existing, attrs.subject_sub, attrs.target_id) do
      {:ok, existing}
    end
  end

  defp take_existing_release(existing, attrs) do
    with :ok <-
           assert_existing_release(
             existing,
             attrs.subject_sub,
             attrs.repo_id,
             attrs.tag_name,
             attrs.target_id
           ) do
      {:ok, existing}
    end
  end

  defp insert_authorship_row(attrs) do
    case Repo.insert(Cert.changeset(%Cert{}, attrs)) do
      {:ok, cert} ->
        {:ok, cert}

      {:error, %Ecto.Changeset{} = cs} ->
        recover_authorship_unique(attrs, cs)
    end
  end

  defp insert_release_row(attrs) do
    case Repo.insert(Cert.changeset(%Cert{}, attrs)) do
      {:ok, cert} ->
        {:ok, cert}

      {:error, %Ecto.Changeset{} = cs} ->
        recover_release_unique(attrs, cs)
    end
  end

  defp recover_authorship_unique(attrs, cs) do
    if unique_violation?(cs, :vcs_certs_authorship_commit_index) do
      case Cert.get_authorship(attrs.target_id) do
        %Cert{} = existing -> take_existing_authorship(existing, attrs)
        nil -> {:error, cs}
      end
    else
      {:error, cs}
    end
  end

  defp recover_release_unique(attrs, cs) do
    if unique_violation?(cs, :vcs_certs_release_repo_tag_index) do
      case Cert.get_release(attrs.repo_id, attrs.tag_name) do
        %Cert{} = existing -> take_existing_release(existing, attrs)
        nil -> {:error, cs}
      end
    else
      {:error, cs}
    end
  end

  defp unique_violation?(%Ecto.Changeset{errors: errors}, index_name) do
    Enum.any?(errors, fn
      {_field, {_msg, opts}} ->
        opts[:constraint] == :unique and opts[:constraint_name] == index_name

      _ ->
        false
    end)
  end

  defp signed_attrs(
         cert_kind,
         subject_sub,
         commit_hash,
         repo_id,
         tag_name,
         issued_at_ms,
         kid,
         message
       ) do
    priv_key = signing_priv_key!()
    target_hash = Assets.Blake3.hash_hex(message)
    sig_bin = :crypto.sign(:eddsa, :none, message, [priv_key, :ed25519])
    signature = Base.encode64(sig_bin)

    %{
      cert_id: generate_id(),
      subject_sub: subject_sub,
      cert_kind: cert_kind,
      target_id: commit_hash,
      repo_id: repo_id,
      tag_name: tag_name,
      issued_at_ms: issued_at_ms,
      kid: kid,
      message_version: @message_version,
      target_hash: target_hash,
      signature: signature
    }
  end

  defp now_ms do
    if Cert.mix_test_env?() do
      case Application.get_env(:assets, :vcs_test_issued_at_ms) do
        ms when is_integer(ms) and ms >= 0 -> ms
        _ -> System.system_time(:millisecond)
      end
    else
      System.system_time(:millisecond)
    end
  end

  defp signing_priv_key! do
    case Application.get_env(:assets, :cert_signing_priv_key) do
      nil -> raise "Assets :cert_signing_priv_key not configured"
      b64 -> Base.decode64!(b64)
    end
  end

  defp generate_id do
    :crypto.strong_rand_bytes(16)
    |> Base.encode16(case: :lower)
    |> then(fn hex ->
      <<a::binary-8, b::binary-4, c::binary-4, d::binary-4, e::binary-12>> = hex
      "#{a}-#{b}-#{c}-#{d}-#{e}"
    end)
  end
end
