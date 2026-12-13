defmodule World.WtTicket do
  @moduledoc """
  Issues short-lived WebTransport tickets (x0155 / design §6.1).

  Same RS256 keys / JWKS as Room Tokens. `aud` is the configured Gateway URI
  (`:wt_endpoint`), **never** the fixed string `alchemy-wt-gateway`.

  Guarantees: guest-only claims (`role=guest`), `renewable_until > exp`, `spk_hash`
  (SHA-256 hex of raw `session_pub`), fail-closed on missing/invalid `wire_cap` or
  empty endpoint.
  Non-guarantees: lease renewal execution (x015d), Gateway / Browser runtime,
  allocate signing (relay-agent · x0157).

  Shared claim vectors: `protocol/testdata/wt_ticket/` (Rust `alchemy_protocol::wt_ticket`).
  """

  alias World.Token.Keys

  @session_pub_bytes 32
  # Forbidden fixed audience (slice / D4): real `aud` must be a Gateway URI.
  @forbidden_aud "alchemy-wt-gateway"

  @type issue_ok ::
          {:ok, token :: String.t(), jti :: String.t(), wt_endpoint :: String.t(),
           ttl :: non_neg_integer()}

  @doc """
  Sign a guest WT ticket.

  `session_pub` is the raw 32-byte Ed25519 public key (same as Room Token `cnf.spk`).
  """
  @spec generate(String.t(), String.t(), String.t(), binary()) ::
          issue_ok() | {:error, term()}
  def generate(room_id, sub, wire_cap, session_pub)
      when is_binary(room_id) and is_binary(sub) and is_binary(wire_cap) and
             is_binary(session_pub) and byte_size(session_pub) == @session_pub_bytes do
    with :ok <- validate_generate_args(room_id, sub, wire_cap),
         {:ok, endpoint} <- configured_endpoint() do
      sign_ticket(room_id, sub, wire_cap, session_pub, endpoint)
    end
  end

  def generate(_, _, _, _), do: {:error, :invalid_wt_ticket_args}

  @doc "Normalize Gateway URI: trim; strip **one** trailing `/` unless exactly `/`."
  @spec normalize_endpoint(String.t()) :: String.t()
  def normalize_endpoint(raw) when is_binary(raw) do
    trimmed = String.trim(raw)

    cond do
      trimmed == "/" -> "/"
      String.ends_with?(trimmed, "/") -> String.replace_suffix(trimmed, "/", "")
      true -> trimmed
    end
  end

  def normalize_endpoint(_), do: ""

  @doc "Lowercase hex SHA-256 of raw `session_pub` (protocol recommended `spk_hash`)."
  @spec spk_hash(binary()) :: String.t()
  def spk_hash(session_pub)
      when is_binary(session_pub) and byte_size(session_pub) == @session_pub_bytes do
    :crypto.hash(:sha256, session_pub) |> Base.encode16(case: :lower)
  end

  @spec verify(String.t()) :: {:ok, map()} | {:error, term()}
  def verify(token) when is_binary(token) do
    with {:ok, endpoint} <- configured_endpoint(),
         {:ok, %{"kid" => kid}} <- peek_kid(token),
         {:ok, signer} <- Keys.signer_for_kid(kid),
         {:ok, claims} <- Joken.verify_and_validate(token_config(endpoint), token, signer),
         :ok <- validate_lifetime_relation(claims),
         :ok <- validate_aud(claims, endpoint) do
      {:ok, claims}
    else
      {:error, reason} -> {:error, reason}
      other -> {:error, {:unexpected, other}}
    end
  end

  def verify(_), do: {:error, :invalid_token}

  defp configured_endpoint do
    case Application.get_env(:world, :wt_endpoint) do
      raw when is_binary(raw) ->
        endpoint = normalize_endpoint(raw)

        cond do
          endpoint == "" ->
            {:error, :wt_endpoint_unconfigured}

          endpoint == @forbidden_aud ->
            {:error, :wt_endpoint_forbidden_aud}

          true ->
            {:ok, endpoint}
        end

      _ ->
        {:error, :wt_endpoint_unconfigured}
    end
  end

  defp validate_generate_args(room_id, sub, wire_cap) do
    cond do
      sub == "" ->
        {:error, :invalid_wt_ticket_args}

      not World.RoomId.valid?(room_id) ->
        {:error, :invalid_wt_ticket_args}

      not valid_wire_cap?(wire_cap) ->
        {:error, :invalid_wt_ticket_args}

      true ->
        :ok
    end
  end

  defp sign_ticket(room_id, sub, wire_cap, session_pub, endpoint) do
    ttl = Application.fetch_env!(:world, :wt_ticket_ttl_seconds)
    renewable = Application.fetch_env!(:world, :wt_ticket_renewable_seconds)

    with :ok <- ensure_renewable_window(ttl, renewable) do
      # Same wall-clock for iat/exp/renewable_until so a second boundary cannot make
      # Joken's default_exp drift past a separately computed renewable_until.
      now = System.system_time(:second)
      jti = uuid_v4()
      exp = now + ttl
      renewable_until = now + renewable

      extra = %{
        "sub" => sub,
        "room_id" => room_id,
        "wire_cap" => wire_cap,
        "role" => "guest",
        "jti" => jti,
        "iat" => now,
        "nbf" => now,
        "exp" => exp,
        "renewable_until" => renewable_until,
        "spk_hash" => spk_hash(session_pub)
      }

      case Joken.generate_and_sign(token_config(endpoint), extra, Keys.signer()) do
        {:ok, token, claims} ->
          finalize_signed_ticket(token, claims, jti, endpoint, ttl, exp, renewable_until)

        {:error, reason} ->
          {:error, reason}
      end
    end
  end

  defp ensure_renewable_window(ttl, renewable) when renewable > ttl, do: :ok
  defp ensure_renewable_window(_, _), do: {:error, :invalid_wt_ticket_ttl}

  defp finalize_signed_ticket(token, claims, jti, endpoint, ttl, exp, renewable_until) do
    claim_exp = Map.fetch!(claims, "exp")
    claim_ru = Map.fetch!(claims, "renewable_until")

    if claim_exp == exp and claim_ru == renewable_until and claim_ru > claim_exp do
      {:ok, token, jti, endpoint, ttl}
    else
      {:error, :invalid_wt_ticket_ttl}
    end
  end

  defp token_config(audience) do
    ttl = Application.fetch_env!(:world, :wt_ticket_ttl_seconds)
    issuer = Application.fetch_env!(:world, :room_token_issuer)

    Joken.Config.default_claims(default_exp: ttl, iss: issuer, aud: audience)
    |> Joken.Config.add_claim("sub", fn -> nil end, &is_binary/1)
    |> Joken.Config.add_claim("room_id", fn -> nil end, &World.RoomId.valid?/1)
    |> Joken.Config.add_claim("wire_cap", fn -> nil end, &valid_wire_cap?/1)
    |> Joken.Config.add_claim("role", fn -> nil end, &(&1 == "guest"))
    |> Joken.Config.add_claim("jti", fn -> nil end, &valid_jti?/1)
    |> Joken.Config.add_claim("renewable_until", fn -> nil end, &is_integer/1)
    |> Joken.Config.add_claim("spk_hash", fn -> nil end, &valid_spk_hash?/1)
  end

  defp validate_lifetime_relation(%{"exp" => exp, "renewable_until" => ru})
       when is_integer(exp) and is_integer(ru) and ru > exp,
       do: :ok

  defp validate_lifetime_relation(_), do: {:error, :renewable_until_not_after_exp}

  defp validate_aud(%{"aud" => aud}, endpoint) when is_binary(aud) do
    if normalize_endpoint(aud) == endpoint,
      do: :ok,
      else: {:error, :aud_mismatch}
  end

  defp validate_aud(_, _), do: {:error, :aud_mismatch}

  defp valid_wire_cap?(cap) when is_binary(cap) and cap != "" do
    byte_size(cap) <= 64 and Regex.match?(~r/^[A-Za-z0-9_-]+$/, cap)
  end

  defp valid_wire_cap?(_), do: false

  defp valid_jti?(jti) when is_binary(jti) and jti != "", do: not String.contains?(jti, "/")
  defp valid_jti?(_), do: false

  defp valid_spk_hash?(hash) when is_binary(hash) do
    byte_size(hash) == 64 and Regex.match?(~r/^[0-9a-f]+$/, hash)
  end

  defp valid_spk_hash?(_), do: false

  defp peek_kid(token) do
    case Joken.peek_header(token) do
      {:ok, %{"kid" => kid}} when is_binary(kid) and kid != "" ->
        {:ok, %{"kid" => kid}}

      {:ok, _} ->
        {:error, :missing_kid}

      {:error, reason} ->
        {:error, reason}
    end
  end

  defp uuid_v4 do
    <<a::32, b::16, c::16, d::16, e::48>> = :crypto.strong_rand_bytes(16)
    c = Bitwise.bor(Bitwise.band(c, 0x0FFF), 0x4000)
    d = Bitwise.bor(Bitwise.band(d, 0x3FFF), 0x8000)

    :io_lib.format("~8.16.0b-~4.16.0b-~4.16.0b-~4.16.0b-~12.16.0b", [a, b, c, d, e])
    |> IO.iodata_to_binary()
  end
end
