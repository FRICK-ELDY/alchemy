defmodule AuthWeb.SocialController do
  use AuthWeb, :controller

  alias Auth.Social

  def follow(conn, %{"user_id" => user_id}) do
    case Social.follow(conn.assigns.current_user_id, user_id) do
      {:ok, _} ->
        json(conn, %{ok: true, following: user_id})

      {:error, :self} ->
        unprocessable(conn, "cannot_follow_self")

      {:error, :not_found} ->
        not_found(conn, "user_not_found")

      {:error, :already_following} ->
        json(conn, %{ok: true, following: user_id, already: true})

      {:error, _} ->
        unprocessable(conn, "follow_failed")
    end
  end

  def unfollow(conn, %{"user_id" => user_id}) do
    case Social.unfollow(conn.assigns.current_user_id, user_id) do
      :ok ->
        json(conn, %{ok: true})

      {:error, :self} ->
        unprocessable(conn, "cannot_unfollow_self")

      {:error, :not_found} ->
        not_found(conn, "not_following")

      {:error, _} ->
        unprocessable(conn, "unfollow_failed")
    end
  end

  def request_friend(conn, %{"user_id" => user_id}) do
    case Social.request_friend(conn.assigns.current_user_id, user_id) do
      {:ok, row} ->
        conn
        |> put_status(:created)
        |> json(%{ok: true, state: row.state, user_id: user_id})

      {:error, :not_mutual} ->
        unprocessable(conn, "not_mutual")

      {:error, :already_friends} ->
        unprocessable(conn, "already_friends")

      {:error, :already_pending} ->
        unprocessable(conn, "already_pending")

      {:error, :self} ->
        unprocessable(conn, "cannot_friend_self")

      {:error, :not_found} ->
        not_found(conn, "user_not_found")

      {:error, _} ->
        unprocessable(conn, "friend_request_failed")
    end
  end

  def accept_friend(conn, %{"user_id" => user_id}) do
    case Social.accept_friend(conn.assigns.current_user_id, user_id) do
      {:ok, row} ->
        json(conn, %{ok: true, state: row.state, user_id: user_id})

      {:error, :forbidden} ->
        forbidden(conn, "not_addressee")

      {:error, :not_pending} ->
        unprocessable(conn, "not_pending")

      {:error, :not_found} ->
        not_found(conn, "request_not_found")

      {:error, _} ->
        unprocessable(conn, "accept_failed")
    end
  end

  def reject_friend(conn, %{"user_id" => user_id}) do
    case Social.reject_friend(conn.assigns.current_user_id, user_id) do
      :ok ->
        json(conn, %{ok: true})

      {:error, :already_friends} ->
        unprocessable(conn, "already_friends")

      {:error, :not_found} ->
        not_found(conn, "request_not_found")

      {:error, _} ->
        unprocessable(conn, "reject_failed")
    end
  end

  def unfriend(conn, %{"user_id" => user_id}) do
    case Social.unfriend(conn.assigns.current_user_id, user_id) do
      :ok ->
        json(conn, %{ok: true})

      {:error, :not_found} ->
        not_found(conn, "not_friends")

      {:error, _} ->
        unprocessable(conn, "unfriend_failed")
    end
  end

  @doc """
  `POST /api/v1/social/friends/check` body `{"user_ids": [...]}` (x0152).

  Answers only the caller's own friendship with the listed ids (see `Auth.Social.friends_among/2`);
  more than `Auth.Social.max_friends_lookup/0` ids is a 422.
  """
  def check_friends(conn, %{"user_ids" => ids}) when is_list(ids) do
    case Social.friends_among(conn.assigns.current_user_id, ids) do
      {:ok, friend_ids} -> json(conn, %{friend_ids: friend_ids})
      {:error, :too_many} -> unprocessable(conn, "too_many_ids")
    end
  end

  # `user_ids` absent or not a list.
  def check_friends(conn, _params), do: unprocessable(conn, "invalid_user_ids")

  defp unprocessable(conn, code) do
    conn
    |> put_status(:unprocessable_entity)
    |> json(%{error: code})
  end

  defp not_found(conn, code) do
    conn
    |> put_status(:not_found)
    |> json(%{error: code})
  end

  defp forbidden(conn, code) do
    conn
    |> put_status(:forbidden)
    |> json(%{error: code})
  end
end
