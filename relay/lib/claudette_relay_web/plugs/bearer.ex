defmodule ClaudetteRelayWeb.Plugs.Bearer do
  @moduledoc """
  `Authorization: Bearer cra_...` (PROTOCOL.md 5.1). Assigns the token row as
  `conn.assigns.token`, or answers 401. Each action decides whether a
  pre-enrolment token is enough.
  """

  @behaviour Plug

  alias ClaudetteRelay.Tokens
  alias ClaudetteRelayWeb.Errors

  @impl true
  def init(opts), do: opts

  @impl true
  def call(conn, _opts) do
    with ["Bearer " <> value] <- Plug.Conn.get_req_header(conn, "authorization"),
         {:ok, token} <- Tokens.authenticate_access(String.trim(value)) do
      Plug.Conn.assign(conn, :token, token)
    else
      {:error, code} -> Errors.send_error(conn, code)
      _ -> Errors.send_error(conn, :token_invalid)
    end
  end
end
