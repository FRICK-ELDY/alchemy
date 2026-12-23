defmodule AiServer.Protocol do
  @moduledoc """
  親子間 JSON メッセージの厳格なデコードとエンコード。

  ## 保証する

  - `version`（`1` のみ）、`request_id`、`kind`（`"explain"` / `"cancel"` のみ）、
    `payload` の必須・型・許可値を fail-closed で検証する。
  - トップレベルおよびネスト内の未知フィールドを拒否する。
  - 推論バックエンドへ渡す入力（`explain_input`）を許可リストのアトム集合へ正規化し、
    任意の入力文字列がバックエンド側へ流出しないようにする。
  - エラー応答の `message` には固定の静的文言のみを使い、入力本文や識別文字列をエコーしない。

  ## 保証しない

  - フレーム長・境界の検証（`AiServer.Framing` の責務）。
  - 認証・同意判定・ワールド権限チェック（呼び出し側クライアントおよび上位層の責務）。
  """

  @protocol_version 1
  @max_request_id_bytes 128

  @top_level_keys MapSet.new(["version", "request_id", "kind", "payload"])
  @explain_payload_keys MapSet.new(["question_id", "subject"])
  @subject_keys MapSet.new(["shape", "collider", "rigid_body"])
  @propose_box_row_payload_keys MapSet.new(["proposal_id"])
  @cancel_payload_keys MapSet.new(["target_request_id"])

  @question_ids %{
    "why_box_not_falling" => :why_box_not_falling,
    "slow_mock_explain" => :slow_mock_explain
  }

  @proposal_ids %{
    "red_box_row_three" => :red_box_row_three,
    "slow_mock_box_row" => :slow_mock_box_row
  }

  @shapes %{
    "box" => :box
  }

  @colliders %{
    "present" => :present,
    "none" => :none,
    "unknown" => :unknown
  }

  @rigid_bodies %{
    "self" => :self,
    "parent" => :parent,
    "none" => :none,
    "unknown" => :unknown
  }

  @type question_id :: :why_box_not_falling | :slow_mock_explain
  @type proposal_id :: :red_box_row_three | :slow_mock_box_row
  @type shape :: :box
  @type collider :: :present | :none | :unknown
  @type rigid_body :: :self | :parent | :none | :unknown

  @type explain_input :: %{
          question_id: question_id(),
          subject: %{
            shape: shape(),
            collider: collider(),
            rigid_body: rigid_body()
          }
        }

  @type propose_box_row_input :: %{
          proposal_id: proposal_id()
        }

  @type request ::
          {:explain, String.t(), explain_input()}
          | {:propose_box_row, String.t(), propose_box_row_input()}
          | {:cancel, String.t(), String.t()}

  @type error_code ::
          :invalid_utf8
          | :invalid_json
          | :invalid_request
          | :unsupported_version
          | :unsupported_kind
          | :unknown_field
          | :busy
          | :timeout
          | :cancelled
          | :worker_crashed
          | :inference_unavailable
          | :input_token_limit_exceeded
          | :output_token_limit_exceeded
          | :invalid_backend_response

  @doc """
  サポートするプロトコル版を返す。
  """
  @spec version() :: pos_integer()
  def version, do: @protocol_version

  @doc """
  UTF-8 JSON バイト列を検証し、正規化済みリクエストを返す。
  """
  @spec decode_request(binary()) ::
          {:ok, request()} | {:error, error_code(), String.t() | nil}
  def decode_request(payload) when is_binary(payload) do
    with :ok <- validate_utf8(payload),
         {:ok, decoded} <- decode_json(payload),
         :ok <- validate_object(decoded) do
      safe_req_id = extract_safe_request_id(decoded)
      validate_request_map(decoded, safe_req_id)
    end
  end

  @doc """
  `explain` 成功応答を JSON バイト列へエンコードする。
  """
  @spec encode_explain_ok(String.t(), map()) :: binary()
  def encode_explain_ok(request_id, result)
      when is_binary(request_id) and is_map(result) do
    JSON.encode!(%{
      "version" => @protocol_version,
      "request_id" => request_id,
      "kind" => "explain_result",
      "status" => "ok",
      "result" => result
    })
  end

  @doc """
  `propose_box_row` 成功応答を JSON バイト列へエンコードする。
  """
  @spec encode_propose_box_row_ok(String.t(), map()) :: binary()
  def encode_propose_box_row_ok(request_id, result)
      when is_binary(request_id) and is_map(result) do
    JSON.encode!(%{
      "version" => @protocol_version,
      "request_id" => request_id,
      "kind" => "propose_box_row_result",
      "status" => "ok",
      "result" => result
    })
  end

  @doc """
  `cancel` 受付応答を JSON バイト列へエンコードする。
  """
  @spec encode_cancel_ok(String.t(), String.t(), boolean()) :: binary()
  def encode_cancel_ok(request_id, target_request_id, cancelled)
      when is_binary(request_id) and is_binary(target_request_id) and is_boolean(cancelled) do
    JSON.encode!(%{
      "version" => @protocol_version,
      "request_id" => request_id,
      "kind" => "cancel_result",
      "status" => "ok",
      "result" => %{
        "target_request_id" => target_request_id,
        "cancelled" => cancelled
      }
    })
  end

  @doc """
  エラー応答を JSON バイト列へエンコードする。

  `message` には静的文言のみを使用し、入力内容や識別文字列をエコーしない。
  """
  @spec encode_error(String.t() | nil, error_code()) :: binary()
  def encode_error(request_id, code) when is_atom(code) do
    JSON.encode!(%{
      "version" => @protocol_version,
      "request_id" => request_id,
      "kind" => "error",
      "status" => "error",
      "error" => %{
        "code" => Atom.to_string(code),
        "message" => error_message(code)
      }
    })
  end

  @doc """
  `request_id` が契約を満たす文字列かを検証する。
  """
  @spec valid_request_id?(term()) :: boolean()
  def valid_request_id?(value) when is_binary(value) do
    size = byte_size(value)

    size > 0 and size <= @max_request_id_bytes and String.valid?(value) and
      not has_control_char?(value)
  end

  def valid_request_id?(_), do: false

  defp validate_utf8(bin) do
    if String.valid?(bin), do: :ok, else: {:error, :invalid_utf8, nil}
  end

  defp decode_json(bin) do
    case JSON.decode(bin) do
      {:ok, decoded} -> {:ok, decoded}
      {:error, _reason} -> {:error, :invalid_json, nil}
    end
  end

  defp validate_object(value) when is_map(value), do: :ok
  defp validate_object(_), do: {:error, :invalid_request, nil}

  defp extract_safe_request_id(map) do
    case Map.get(map, "request_id") do
      id when is_binary(id) ->
        if valid_request_id?(id), do: id, else: nil

      _ ->
        nil
    end
  end

  defp validate_request_map(map, safe_req_id) do
    with :ok <- validate_version(map, safe_req_id),
         :ok <- check_known_keys(map, @top_level_keys, safe_req_id),
         {:ok, req_id} <- validate_required_request_id(map, safe_req_id),
         {:ok, kind} <- validate_kind(map, req_id),
         {:ok, payload} <- validate_payload_map(map, req_id) do
      validate_kind_payload(kind, req_id, payload)
    end
  end

  defp check_known_keys(map, allowed_keys, safe_req_id) do
    unknown? = Enum.any?(Map.keys(map), fn key -> not MapSet.member?(allowed_keys, key) end)
    if unknown?, do: {:error, :unknown_field, safe_req_id}, else: :ok
  end

  defp validate_version(map, safe_req_id) do
    case Map.fetch(map, "version") do
      {:ok, @protocol_version} -> :ok
      {:ok, v} when is_integer(v) -> {:error, :unsupported_version, safe_req_id}
      _ -> {:error, :invalid_request, safe_req_id}
    end
  end

  defp validate_required_request_id(map, safe_req_id) do
    case Map.fetch(map, "request_id") do
      {:ok, id} ->
        if valid_request_id?(id), do: {:ok, id}, else: {:error, :invalid_request, safe_req_id}

      :error ->
        {:error, :invalid_request, safe_req_id}
    end
  end

  defp validate_kind(map, req_id) do
    case Map.fetch(map, "kind") do
      {:ok, "explain"} -> {:ok, :explain}
      {:ok, "propose_box_row"} -> {:ok, :propose_box_row}
      {:ok, "cancel"} -> {:ok, :cancel}
      {:ok, k} when is_binary(k) -> {:error, :unsupported_kind, req_id}
      _ -> {:error, :invalid_request, req_id}
    end
  end

  defp validate_payload_map(map, req_id) do
    case Map.fetch(map, "payload") do
      {:ok, payload} when is_map(payload) -> {:ok, payload}
      _ -> {:error, :invalid_request, req_id}
    end
  end

  defp validate_kind_payload(:explain, req_id, payload) do
    with :ok <- check_known_keys(payload, @explain_payload_keys, req_id),
         {:ok, question_id} <- fetch_enum(payload, "question_id", @question_ids, req_id),
         {:ok, subject_map} <- fetch_map(payload, "subject", req_id),
         :ok <- check_known_keys(subject_map, @subject_keys, req_id),
         {:ok, shape} <- fetch_enum(subject_map, "shape", @shapes, req_id),
         {:ok, collider} <- fetch_enum(subject_map, "collider", @colliders, req_id),
         {:ok, rigid_body} <- fetch_enum(subject_map, "rigid_body", @rigid_bodies, req_id) do
      {:ok,
       {:explain, req_id,
        %{
          question_id: question_id,
          subject: %{
            shape: shape,
            collider: collider,
            rigid_body: rigid_body
          }
        }}}
    end
  end

  defp validate_kind_payload(:propose_box_row, req_id, payload) do
    with :ok <- check_known_keys(payload, @propose_box_row_payload_keys, req_id),
         {:ok, proposal_id} <- fetch_enum(payload, "proposal_id", @proposal_ids, req_id) do
      {:ok, {:propose_box_row, req_id, %{proposal_id: proposal_id}}}
    end
  end

  defp validate_kind_payload(:cancel, req_id, payload) do
    with :ok <- check_known_keys(payload, @cancel_payload_keys, req_id) do
      case Map.fetch(payload, "target_request_id") do
        {:ok, target_id} ->
          if valid_request_id?(target_id) do
            {:ok, {:cancel, req_id, target_id}}
          else
            {:error, :invalid_request, req_id}
          end

        :error ->
          {:error, :invalid_request, req_id}
      end
    end
  end

  defp fetch_map(map, key, req_id) do
    case Map.fetch(map, key) do
      {:ok, value} when is_map(value) -> {:ok, value}
      _ -> {:error, :invalid_request, req_id}
    end
  end

  defp fetch_enum(map, key, allowed_map, req_id) do
    with {:ok, raw} when is_binary(raw) <- Map.fetch(map, key),
         {:ok, atom_val} <- Map.fetch(allowed_map, raw) do
      {:ok, atom_val}
    else
      _ -> {:error, :invalid_request, req_id}
    end
  end

  defp has_control_char?(<<>>), do: false

  defp has_control_char?(<<byte, rest::binary>>) do
    if byte < 0x20 or byte == 0x7F do
      true
    else
      has_control_char?(rest)
    end
  end

  defp error_message(:invalid_utf8), do: "frame payload must be valid UTF-8"
  defp error_message(:invalid_json), do: "frame payload must be valid JSON"
  defp error_message(:invalid_request), do: "request does not satisfy protocol contract"
  defp error_message(:unsupported_version), do: "unsupported protocol version"
  defp error_message(:unsupported_kind), do: "unsupported message kind"
  defp error_message(:unknown_field), do: "unknown field in request"
  defp error_message(:busy), do: "another explain request is already in flight"
  defp error_message(:timeout), do: "explain request timed out"
  defp error_message(:cancelled), do: "explain request was cancelled"
  defp error_message(:worker_crashed), do: "inference worker terminated unexpectedly"
  defp error_message(:inference_unavailable), do: "local inference backend is unavailable"

  defp error_message(:input_token_limit_exceeded),
    do: "prompt exceeds configured input token limit"

  defp error_message(:output_token_limit_exceeded),
    do: "generation exceeds configured output token limit"

  defp error_message(:invalid_backend_response),
    do: "inference backend returned an invalid response"
end
