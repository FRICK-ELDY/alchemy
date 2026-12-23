defmodule AiServer.Backend.Mock do
  @moduledoc """
  固定入力に対して決定論的な模擬応答を返す Mock バックエンド。

  ## 保証する

  - 実モデル・外部ネットワーク・DB・ファイルシステム・実ユーザー情報を使わずに応答する。
  - `slow_mock_explain` では設定された遅延時間（既定 150 ms）だけ待機し、
    取消・期限超過・同時実行拒否の検証を再現できる。

  ## 保証しない

  - 実モデルによる推論品質。Mock を実モデルとして公開しない。
  """

  @behaviour AiServer.Backend

  @default_slow_delay_ms 150

  @impl true
  def explain(%{question_id: :slow_mock_explain, subject: subject}, opts) do
    delay_ms = Keyword.get(opts, :slow_delay_ms, @default_slow_delay_ms)

    if is_integer(delay_ms) and delay_ms > 0 do
      Process.sleep(delay_ms)
    end

    {:ok, build_explanation(subject, true)}
  end

  def explain(%{question_id: :why_box_not_falling, subject: subject}, opts) do
    delay_ms = Keyword.get(opts, :delay_ms, 0)

    if is_integer(delay_ms) and delay_ms > 0 do
      Process.sleep(delay_ms)
    end

    {:ok, build_explanation(subject, false)}
  end

  @impl true
  def propose_box_row(%{proposal_id: :slow_mock_box_row}, opts) do
    delay_ms = Keyword.get(opts, :slow_delay_ms, @default_slow_delay_ms)

    if is_integer(delay_ms) and delay_ms > 0 do
      Process.sleep(delay_ms)
    end

    {:ok, build_box_row_proposal(true)}
  end

  def propose_box_row(%{proposal_id: :red_box_row_three}, opts) do
    delay_ms = Keyword.get(opts, :delay_ms, 0)

    if is_integer(delay_ms) and delay_ms > 0 do
      Process.sleep(delay_ms)
    end

    {:ok, build_box_row_proposal(false)}
  end

  defp build_box_row_proposal(mock_slow?) do
    %{
      "proposal_id" => "red_box_row_three",
      "shape" => "box",
      "color" => "red",
      "count" => 3,
      "spacing_m" => 1.2,
      "mock" => true,
      "slow" => mock_slow?
    }
  end

  defp build_explanation(%{shape: :box, collider: collider, rigid_body: :none}, mock_slow?) do
    %{
      "candidate_id" => "missing_rigid_body",
      "mock" => true,
      "slow" => mock_slow?,
      "summary" => "No active RigidBody was observed on the box or its parent.",
      "checks" => [
        "Inspect whether a RigidBody component is attached to this box.",
        collider_check(collider)
      ]
    }
  end

  defp build_explanation(%{shape: :box, collider: collider, rigid_body: :unknown}, mock_slow?) do
    %{
      "candidate_id" => "rigid_body_unknown",
      "mock" => true,
      "slow" => mock_slow?,
      "summary" => "RigidBody state could not be confirmed from the provided observation.",
      "checks" => [
        "Confirm whether RigidBody is enabled on the box or an ancestor slot.",
        collider_check(collider)
      ]
    }
  end

  defp build_explanation(%{shape: :box, collider: collider, rigid_body: scope}, mock_slow?)
       when scope in [:self, :parent] do
    %{
      "candidate_id" => "check_rigid_body_constraints",
      "mock" => true,
      "slow" => mock_slow?,
      "summary" => "An active RigidBody was observed; check kinematic or gravity constraints.",
      "checks" => [
        "Verify that the RigidBody is not kinematic or locked on the vertical axis.",
        collider_check(collider)
      ]
    }
  end

  defp collider_check(:present), do: "Collider is present; check if it rests on another surface."
  defp collider_check(:none), do: "No Collider was observed; attach one if contact is expected."

  defp collider_check(:unknown),
    do: "Collider state is unknown; inspect Collider settings locally."
end
