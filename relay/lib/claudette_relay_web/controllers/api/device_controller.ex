defmodule ClaudetteRelayWeb.API.DeviceController do
  @moduledoc "`POST /api/v1/devices/root`: the first device's self-signed root (PROTOCOL.md 6.4)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Devices, RateLimit, Repo, Tokens}
  alias ClaudetteRelayWeb.Errors

  def root(conn, %{"entry" => entry}) when is_map(entry) do
    token = conn.assigns.token

    with :ok <- if(is_nil(token.device_id), do: :ok, else: {:error, :log_not_empty}),
         :ok <- RateLimit.hit(:root_post_account, token.account_id),
         {:ok, {result, tokens}} <- post_root(token, entry) do
      Devices.after_append(token.account_id, result)
      json(conn, %{tokens: tokens, head: result.head})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  def root(conn, _params), do: Errors.send_error(conn, :invalid_request)

  # The append, the rebind and the new pair commit together, under the
  # account lock the append takes, with the token re-checked under it.
  defp post_root(token, entry) do
    Repo.transaction(fn ->
      case Devices.append(token.account_id, entry, root: true, token_id: token.id) do
        {:ok, result} ->
          device_id = result.parsed.subject
          Tokens.rebind_family(token.family_id, device_id)
          {result, Tokens.issue_pair(token.account_id, device_id, token.family_id)}

        {:error, code} ->
          Repo.rollback(code)
      end
    end)
  end
end
