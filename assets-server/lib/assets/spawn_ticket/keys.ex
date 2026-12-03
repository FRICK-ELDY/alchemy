defmodule Assets.SpawnTicket.Keys do
  @moduledoc """
  RS256 signing key for SpawnTicket JWTs + JWKS publication (x00b5).

  Guarantees:
  - key material separate from Origin Cert (`Assets.Vcs.Cert`); public JWKS only
  - relative `spawn_ticket_private_key_path` is rooted at the Mix project root
    (cwd-independent and survives `mix clean` / Windows priv copy; #365)
  - production must supply an absolute `SPAWN_TICKET_PRIVATE_KEY_PATH` (see `runtime.exs`)

  Non-guarantees: automated rotation / revocation lists.
  """

  use GenServer

  require Logger

  def start_link(opts \\ []) do
    GenServer.start_link(__MODULE__, opts, name: __MODULE__)
  end

  @spec signer() :: Joken.Signer.t()
  def signer, do: GenServer.call(__MODULE__, :signer)

  @spec jwks() :: map()
  def jwks, do: GenServer.call(__MODULE__, :jwks)

  @spec signer_for_kid(String.t()) :: {:ok, Joken.Signer.t()} | {:error, :unknown_kid}
  def signer_for_kid(kid) when is_binary(kid),
    do: GenServer.call(__MODULE__, {:signer_for_kid, kid})

  @doc """
  Resolve configured path to an absolute filesystem path.

  Relative paths expand against the Mix project root (source tree `priv/…`), not
  cwd and not `_build/.../lib/assets` (Windows Mix copies priv into `_build`).
  Absolute paths are returned unchanged. Production must configure an absolute
  path via `SPAWN_TICKET_PRIVATE_KEY_PATH`.
  """
  @spec resolve_key_path!(Path.t()) :: String.t()
  def resolve_key_path!(path) when is_binary(path) do
    case Path.type(path) do
      :absolute ->
        path

      _relative ->
        Path.expand(path, project_root!())
    end
  end

  defp project_root! do
    cond do
      Code.ensure_loaded?(Mix.Project) and function_exported?(Mix.Project, :project_file, 0) and
          is_binary(Mix.Project.project_file()) ->
        Path.dirname(Mix.Project.project_file())

      true ->
        raise ArgumentError,
              "SpawnTicket relative key path requires Mix project root; set an absolute SPAWN_TICKET_PRIVATE_KEY_PATH"
    end
  end

  @impl true
  def init(_opts), do: {:ok, nil, {:continue, :load_keys}}

  @impl true
  def handle_continue(:load_keys, _state), do: {:noreply, load_key_state!()}

  @impl true
  def handle_call(:signer, _from, %{active_signer: signer} = state),
    do: {:reply, signer, state}

  @impl true
  def handle_call(:jwks, _from, %{jwks: jwks} = state), do: {:reply, jwks, state}

  @impl true
  def handle_call({:signer_for_kid, kid}, _from, %{signers_by_kid: signers} = state) do
    reply =
      case Map.fetch(signers, kid) do
        {:ok, signer} -> {:ok, signer}
        :error -> {:error, :unknown_kid}
      end

    {:reply, reply, state}
  end

  defp load_key_state! do
    configured = Application.fetch_env!(:assets, :spawn_ticket_private_key_path)
    path = resolve_key_path!(configured)
    {pem, source} = load_or_generate_private_key!(path)
    entry = build_key_entry(pem)

    Logger.info(
      "spawn_ticket_key source=#{source} configured=#{configured} resolved=#{path} kid=#{entry.kid}"
    )

    %{
      active_signer: entry.signer,
      signers_by_kid: %{entry.kid => entry.signer},
      jwks: %{"keys" => [entry.jwk]}
    }
  end

  defp build_key_entry(pem) do
    jwk = JOSE.JWK.from_pem(pem)
    public_jwk = JOSE.JWK.to_public(jwk)
    kid = thumbprint_kid(public_jwk)
    {_fields, jwk_map} = JOSE.JWK.to_map(public_jwk)

    %{
      kid: kid,
      signer: Joken.Signer.create("RS256", %{"pem" => pem}, %{"kid" => kid}),
      jwk:
        jwk_map
        |> Map.put("kid", kid)
        |> Map.put("use", "sig")
        |> Map.put("alg", "RS256")
    }
  end

  defp load_or_generate_private_key!(path) do
    if File.exists?(path) do
      {File.read!(path), :existing}
    else
      if Application.get_env(:assets, :spawn_ticket_generate_key_on_startup, false) do
        {generate_and_write_key_pair!(path), :generated}
      else
        raise ArgumentError,
              "SpawnTicket private key not found at #{path}. Key generation is disabled."
      end
    end
  end

  defp generate_and_write_key_pair!(private_path) do
    Logger.info("spawn_ticket_key generating path=#{private_path}")

    jwk = JOSE.JWK.generate_key({:rsa, 2048})
    {_type, private_pem} = JOSE.JWK.to_pem(jwk)
    {_type, public_pem} = JOSE.JWK.to_pem(JOSE.JWK.to_public(jwk))

    public_path = public_key_path(private_path)
    File.mkdir_p!(Path.dirname(private_path))
    File.write!(private_path, private_pem)
    File.chmod!(private_path, 0o600)
    File.write!(public_path, public_pem)
    private_pem
  end

  defp public_key_path(private_path) do
    case String.replace(private_path, "private", "public") do
      ^private_path ->
        Path.rootname(private_path) <> "_public" <> Path.extname(private_path)

      public_path ->
        public_path
    end
  end

  defp thumbprint_kid(jwk) do
    case JOSE.JWK.thumbprint(jwk) do
      {:kid, kid} -> kid
      kid when is_binary(kid) -> kid
    end
  end
end
