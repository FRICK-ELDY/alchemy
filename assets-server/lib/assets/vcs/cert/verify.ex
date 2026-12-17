defmodule Assets.Vcs.Cert.Verify do
  @moduledoc """
  Online (`verify/1`) and offline (`verify_offline_authorship/6`, `verify_offline_release/8`)
  Origin Certificate v2 signature verification (x00ca).

  Guarantees: fail-closed BLAKE3 target_hash and Ed25519 signature verification against
  canonical v2 messages and caller-supplied or current public key.
  Non-guarantees: certificate issuance, CA chain validation, or historical key lookup by `kid`.

  Internal implementation unit for `Assets.Vcs.Cert`; external callers should use `Assets.Vcs.Cert`.
  """

  alias Assets.Repo
  alias Assets.Vcs.Cert

  @message_version "v2"

  @spec verify(String.t()) :: :ok | {:error, :tampered | :not_found | term()}
  def verify(cert_id) do
    case Repo.get(Cert, cert_id) do
      nil -> {:error, :not_found}
      %Cert{} = cert -> verify_stored(cert)
    end
  end

  @doc """
  Offline Authorship verify — no DB.

  `pub_key_b64` is the Ed25519 public key (raw 32 bytes, Base64) that should match
  the signing `kid`. When omitted, uses current `:cert_signing_pub_key` (see moduledoc).
  """
  @spec verify_offline_authorship(
          String.t(),
          String.t(),
          non_neg_integer(),
          String.t(),
          String.t(),
          String.t() | nil
        ) :: :ok | {:error, :tampered | term()}
  def verify_offline_authorship(
        commit_hash,
        author_sub,
        issued_at_ms,
        kid,
        signature,
        pub_key_b64 \\ nil
      )

  def verify_offline_authorship(
        commit_hash,
        author_sub,
        issued_at_ms,
        kid,
        signature,
        pub_key_b64
      )
      when is_binary(commit_hash) and is_binary(author_sub) and is_integer(issued_at_ms) and
             issued_at_ms >= 0 and is_binary(kid) and is_binary(signature) and
             (is_binary(pub_key_b64) or is_nil(pub_key_b64)) do
    with :ok <- Cert.validate_pipe_free(author_sub, :invalid_subject_sub),
         :ok <- Cert.validate_pipe_free(kid, :invalid_kid),
         {:ok, pub} <- resolve_pub_key(pub_key_b64) do
      message = Cert.authorship_message(commit_hash, author_sub, issued_at_ms, kid)
      verify_signature(message, signature, pub)
    end
  end

  def verify_offline_authorship(_, _, _, _, _, _), do: {:error, :tampered}

  @doc """
  Offline Release verify — no DB. Same `pub_key_b64` contract as Authorship.
  """
  @spec verify_offline_release(
          String.t(),
          String.t(),
          String.t(),
          String.t(),
          non_neg_integer(),
          String.t(),
          String.t(),
          String.t() | nil
        ) :: :ok | {:error, :tampered | term()}
  def verify_offline_release(
        repo_id,
        tag_name,
        commit_hash,
        signer_sub,
        issued_at_ms,
        kid,
        signature,
        pub_key_b64 \\ nil
      )

  def verify_offline_release(
        repo_id,
        tag_name,
        commit_hash,
        signer_sub,
        issued_at_ms,
        kid,
        signature,
        pub_key_b64
      ) do
    if offline_release_args_ok?(
         repo_id,
         tag_name,
         commit_hash,
         signer_sub,
         issued_at_ms,
         kid,
         signature,
         pub_key_b64
       ) do
      do_verify_offline_release(
        repo_id,
        tag_name,
        commit_hash,
        signer_sub,
        issued_at_ms,
        kid,
        signature,
        pub_key_b64
      )
    else
      {:error, :tampered}
    end
  end

  defp offline_release_args_ok?(
         repo_id,
         tag_name,
         commit_hash,
         signer_sub,
         issued_at_ms,
         kid,
         signature,
         pub_key_b64
       ) do
    offline_release_ids_ok?(repo_id, tag_name, commit_hash, signer_sub) and
      offline_release_sig_ok?(issued_at_ms, kid, signature, pub_key_b64)
  end

  defp offline_release_ids_ok?(repo_id, tag_name, commit_hash, signer_sub) do
    is_binary(repo_id) and is_binary(tag_name) and is_binary(commit_hash) and
      is_binary(signer_sub)
  end

  defp offline_release_sig_ok?(issued_at_ms, kid, signature, pub_key_b64) do
    is_integer(issued_at_ms) and issued_at_ms >= 0 and is_binary(kid) and
      is_binary(signature) and (is_binary(pub_key_b64) or is_nil(pub_key_b64))
  end

  defp do_verify_offline_release(
         repo_id,
         tag_name,
         commit_hash,
         signer_sub,
         issued_at_ms,
         kid,
         signature,
         pub_key_b64
       ) do
    with :ok <- validate_release_offline_fields(signer_sub, tag_name, repo_id, kid),
         {:ok, pub} <- resolve_pub_key(pub_key_b64) do
      message =
        Cert.release_message(repo_id, tag_name, commit_hash, signer_sub, issued_at_ms, kid)

      verify_signature(message, signature, pub)
    end
  end

  defp validate_release_offline_fields(signer_sub, tag_name, repo_id, kid) do
    with :ok <- Cert.validate_pipe_free(signer_sub, :invalid_subject_sub),
         :ok <- Cert.validate_pipe_free(tag_name, :invalid_tag_name),
         :ok <- Cert.validate_pipe_free(repo_id, :invalid_repo_id) do
      Cert.validate_pipe_free(kid, :invalid_kid)
    end
  end

  defp verify_stored(%Cert{
         cert_kind: "commit",
         subject_sub: subject_sub,
         target_id: commit_hash,
         issued_at_ms: issued_at_ms,
         kid: kid,
         message_version: @message_version,
         target_hash: stored_hash,
         signature: signature
       }) do
    message = Cert.authorship_message(commit_hash, subject_sub, issued_at_ms, kid)
    check_hash_and_sig(message, stored_hash, signature)
  end

  defp verify_stored(%Cert{
         cert_kind: "release",
         subject_sub: subject_sub,
         target_id: commit_hash,
         repo_id: repo_id,
         tag_name: tag_name,
         issued_at_ms: issued_at_ms,
         kid: kid,
         message_version: @message_version,
         target_hash: stored_hash,
         signature: signature
       })
       when is_binary(repo_id) and is_binary(tag_name) do
    message = Cert.release_message(repo_id, tag_name, commit_hash, subject_sub, issued_at_ms, kid)
    check_hash_and_sig(message, stored_hash, signature)
  end

  defp verify_stored(_), do: {:error, :tampered}

  defp check_hash_and_sig(message, stored_hash, signature) do
    expected_hash = Assets.Blake3.hash_hex(message)

    if expected_hash != stored_hash do
      {:error, :tampered}
    else
      with {:ok, pub} <- resolve_pub_key(nil) do
        verify_signature(message, signature, pub)
      end
    end
  end

  defp verify_signature(message, signature, pub_key) do
    case Base.decode64(signature) do
      :error ->
        {:error, :tampered}

      {:ok, sig_bin} ->
        if :crypto.verify(:eddsa, :none, message, sig_bin, [pub_key, :ed25519]) do
          :ok
        else
          {:error, :tampered}
        end
    end
  end

  defp resolve_pub_key(nil), do: {:ok, signing_pub_key!()}

  defp resolve_pub_key(b64) when is_binary(b64) do
    case Base.decode64(b64) do
      {:ok, pub} when byte_size(pub) == 32 -> {:ok, pub}
      _ -> {:error, :tampered}
    end
  end

  defp signing_pub_key! do
    case Application.get_env(:assets, :cert_signing_pub_key) do
      nil -> raise "Assets :cert_signing_pub_key not configured"
      b64 -> Base.decode64!(b64)
    end
  end
end
