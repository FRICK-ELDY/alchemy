defmodule AiServer.TelemetryLog do
  @moduledoc """
  診断ログ出力モジュール（stderr 専用・本文／識別子非記録）。

  ## 保証する

  - 出力するフィールドを結果区分（`event`, `kind`, `status`, `error_code`）、
    所要時間（`duration_ms`）、実行中件数（`in_flight_count`）の列挙・数値のみに限定する。
  - `request_id`・要求本文・応答本文・任意のユーザー文字列をログへ渡さない。
  """

  require Logger

  @doc """
  要求の完了・拒否・障害イベントを安全なメタデータのみで記録する。
  """
  @spec log_event(atom(), keyword()) :: :ok
  def log_event(event, fields \\ []) when is_atom(event) and is_list(fields) do
    metadata =
      [event: event]
      |> maybe_put_atom(fields, :kind)
      |> maybe_put_atom(fields, :status)
      |> maybe_put_atom(fields, :error_code)
      |> maybe_put_non_neg_int(fields, :duration_ms)
      |> maybe_put_non_neg_int(fields, :in_flight_count)

    case Keyword.get(fields, :level, :info) do
      :warning -> Logger.warning("ai_server_event", metadata)
      :error -> Logger.error("ai_server_event", metadata)
      _ -> Logger.info("ai_server_event", metadata)
    end
  end

  defp maybe_put_atom(acc, fields, key) do
    case Keyword.get(fields, key) do
      val when is_atom(val) and not is_nil(val) -> Keyword.put(acc, key, val)
      _ -> acc
    end
  end

  defp maybe_put_non_neg_int(acc, fields, key) do
    case Keyword.get(fields, key) do
      val when is_integer(val) and val >= 0 -> Keyword.put(acc, key, val)
      _ -> acc
    end
  end
end
