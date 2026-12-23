defmodule AiServer do
  @moduledoc """
  任意起動の AI 共同制作サービス（Optional Profile・Mock 実装）。

  ## 保証する

  - 標準構成（`auth-server` / `assets-server` / `world-server` / `client`）とは
    完全に分離された独立 Elixir/OTP アプリとして動作し、外部ネットワーク・DB・
    実モデル・実ユーザー情報を必要としない。
  - 親子専用の標準入出力（長さ付き UTF-8 JSON フレーム、既定上限 16 KiB）で
    `explain` と `cancel` のみを受け付け、入力受付ループと推論仕事を分離する。
  - 同時実行数は 1 件・待ち行列なしとし、処理中の追加相談は拒否（`busy`）する。
  - 取消・期限超過・ワーカー異常終了・親切断のいずれでも二重応答・自動再送・
    子プロセス残留を起こさない。
  - 診断ログ（stderr）には結果区分・所要時間・件数のみを記録し、
    要求本文・応答本文・識別文字列を出力しない。

  ## 保証しない

  - 実モデルによる推論品質、対話の永続化、クライアント UI、実ルームへの接続、
    ワールド編集権限。Mock を実モデルとして公開しない。
  """

  @doc """
  サポートするプロトコル版を返す。
  """
  @spec protocol_version() :: pos_integer()
  def protocol_version, do: AiServer.Protocol.version()

  @doc """
  1 フレームあたりの既定最大バイト数（16 KiB）を返す。
  """
  @spec default_max_frame_bytes() :: pos_integer()
  def default_max_frame_bytes, do: AiServer.Framing.default_max_frame_bytes()
end
