defmodule Assets.Vcs.Cert.SigningKey do
  @moduledoc """
  Boot-time loading of the Origin Cert Ed25519 signing key (s-1203).

  The key file is an unencrypted PKCS#8 Ed25519 private key in PEM form, as written by
  `openssl genpkey -algorithm ed25519`.

  Guarantees:
  - Reads `:cert_signing_private_key_path` and derives the public key from the private key,
    then sets `:cert_signing_priv_key` and `:cert_signing_pub_key` (Base64 of the raw 32 bytes).
  - Raises `ArgumentError` when the path is unset, the file is missing or unreadable, the
    content is not a single unencrypted PKCS#8 Ed25519 private key, or `:cert_signing_kid`
    is invalid. The application calls `load!/0` at boot, so the server does not start.
  - Writes a new key only when the file does not exist and
    `:cert_signing_generate_key_on_startup` is `true`. An existing file is never replaced.
  - Logs and error messages carry only the source, path, and `kid`, never key material.
  - Relative paths are rooted at the Mix project root. Production requires an absolute
    `ORIGIN_CERT_PRIVATE_KEY_PATH` (see `config/runtime.exs`).

  Non-guarantees: external KMS, key rotation, re-signing existing certs, and verification
  against more than one `kid`.

  Internal implementation unit for `Assets.Vcs.Cert`; external callers should use `Assets.Vcs.Cert`.
  """

  require Logger

  # RFC 8410 PrivateKeyInfo for Ed25519, followed by the 32-byte seed.
  @pkcs8_ed25519_prefix <<0x30, 0x2E, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2B, 0x65, 0x70,
                          0x04, 0x22, 0x04, 0x20>>
  @max_key_file_bytes 4_096
  @kid_format ~r/\A[A-Za-z0-9._:-]{1,64}\z/

  @doc """
  Load the configured signing key into the `:assets` application environment.

  Raises `ArgumentError` on any missing or invalid configuration, or when a new key
  cannot be written.
  """
  @spec load!() :: :ok
  def load! do
    kid = validate_kid!(Application.get_env(:assets, :cert_signing_kid))
    path = resolve_key_path!(Application.get_env(:assets, :cert_signing_private_key_path))
    {priv, source} = read_or_generate!(path)
    {pub, _priv} = :crypto.generate_key(:eddsa, :ed25519, priv)

    Application.put_env(:assets, :cert_signing_priv_key, Base.encode64(priv))
    Application.put_env(:assets, :cert_signing_pub_key, Base.encode64(pub))

    Logger.info("origin_cert_key source=#{source} path=#{path} kid=#{kid}")
    :ok
  end

  @doc """
  Resolve a configured key path to an absolute path.

  Relative paths expand against the Mix project root.
  """
  @spec resolve_key_path!(term()) :: String.t()
  def resolve_key_path!(path) when is_binary(path) and path != "" do
    case Path.type(path) do
      :absolute -> path
      _relative -> Path.expand(path, project_root!())
    end
  end

  def resolve_key_path!(_path) do
    raise ArgumentError,
          "Origin Cert private key path is not configured; set ORIGIN_CERT_PRIVATE_KEY_PATH"
  end

  defp project_root! do
    if Code.ensure_loaded?(Mix.Project) and function_exported?(Mix.Project, :project_file, 0) and
         is_binary(Mix.Project.project_file()) do
      Path.dirname(Mix.Project.project_file())
    else
      raise ArgumentError,
            "Origin Cert relative key path requires Mix project root; set an absolute ORIGIN_CERT_PRIVATE_KEY_PATH"
    end
  end

  defp validate_kid!(kid) do
    if is_binary(kid) and Regex.match?(@kid_format, kid) do
      kid
    else
      raise ArgumentError,
            "Origin Cert kid must be 1-64 characters of [A-Za-z0-9._:-]; check ORIGIN_CERT_KID"
    end
  end

  defp read_or_generate!(path) do
    case File.stat(path) do
      {:ok, %File.Stat{type: :regular, size: size}} when size <= @max_key_file_bytes ->
        {read_key!(path), :existing}

      {:ok, %File.Stat{}} ->
        invalid_key!(path)

      {:error, :enoent} ->
        generate_or_fail!(path)

      {:error, reason} ->
        unreadable_key!(path, reason)
    end
  end

  defp read_key!(path) do
    case File.read(path) do
      {:ok, pem} -> decode_pem!(pem, path)
      {:error, reason} -> unreadable_key!(path, reason)
    end
  end

  defp decode_pem!(pem, path) do
    case decode_pem(pem) do
      {:ok, priv} -> priv
      :error -> invalid_key!(path)
    end
  end

  defp decode_pem(pem) do
    case :public_key.pem_decode(pem) do
      [{:PrivateKeyInfo, <<@pkcs8_ed25519_prefix, priv::binary-size(32)>>, :not_encrypted}] ->
        {:ok, priv}

      _other ->
        :error
    end
  rescue
    # Decoder exceptions may embed file content, so drop them.
    _error -> :error
  end

  defp generate_or_fail!(path) do
    if Application.get_env(:assets, :cert_signing_generate_key_on_startup, false) == true do
      {generate!(path), :generated}
    else
      raise ArgumentError,
            "Origin Cert private key not found at #{path}. Key generation is disabled."
    end
  end

  defp generate!(path) do
    {_pub, priv} = :crypto.generate_key(:eddsa, :ed25519)

    pem =
      :public_key.pem_encode([{:PrivateKeyInfo, @pkcs8_ed25519_prefix <> priv, :not_encrypted}])

    with :ok <- File.mkdir_p(Path.dirname(path)),
         {:ok, io} <- File.open(path, [:write, :exclusive, :binary]) do
      write_new_key!(io, path, pem)
      priv
    else
      {:error, reason} -> create_failed!(path, reason)
    end
  end

  defp write_new_key!(io, path, pem) do
    result =
      try do
        with :ok <- File.chmod(path, 0o600), do: :file.write(io, pem)
      after
        File.close(io)
      end

    case result do
      :ok ->
        :ok

      {:error, reason} ->
        # Remove the partial file this call created so a later boot can retry.
        File.rm(path)
        create_failed!(path, reason)
    end
  end

  @spec create_failed!(String.t(), term()) :: no_return()
  defp create_failed!(path, reason) do
    raise ArgumentError,
          "Origin Cert private key could not be created at #{path} (#{inspect(reason)})"
  end

  @spec invalid_key!(String.t()) :: no_return()
  defp invalid_key!(path) do
    raise ArgumentError,
          "Origin Cert private key at #{path} must be a single unencrypted PKCS#8 Ed25519 PEM private key"
  end

  @spec unreadable_key!(String.t(), term()) :: no_return()
  defp unreadable_key!(path, reason) do
    raise ArgumentError,
          "Origin Cert private key at #{path} could not be read (#{inspect(reason)})"
  end
end
