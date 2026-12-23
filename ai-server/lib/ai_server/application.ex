defmodule AiServer.Application do
  @moduledoc """
  `ai_server` の OTP Application。

  公開ポートや分散 Erlang 接続を開かず、推論仕事を実行する
  `AiServer.WorkerSupervisor`（`Task.Supervisor`）のみを起動する。
  """

  use Application

  @impl true
  def start(_type, _args) do
    children = [
      {Task.Supervisor, name: AiServer.WorkerSupervisor}
    ]

    opts = [strategy: :one_for_one, name: AiServer.Supervisor]
    Supervisor.start_link(children, opts)
  end
end
