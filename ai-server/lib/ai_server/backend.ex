defmodule AiServer.Backend do
  @moduledoc """
  推論バックエンドの Behaviour。

  `AiServer.Session` はこの Behaviour を通じて独立ワーカープロセス上で推論を実行する。
  初期実装は固定入力に対する `AiServer.Backend.Mock` のみとし、後続スライスで
  ローカル Rust Port 実装を差し替え可能にする。
  """

  alias AiServer.Protocol

  @doc """
  正規化済み `explain` 入力から応答マップを返す。
  """
  @callback explain(Protocol.explain_input(), keyword()) :: {:ok, map()} | {:error, atom()}
end
