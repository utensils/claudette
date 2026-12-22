defmodule ClaudetteRelayWeb.OidcController do
  @moduledoc """
  The browser half of OIDC sign-in (PROTOCOL.md 5.3 steps 2 and 3): the
  one-time link, the IdP callback, and the confirmation page with the user
  code. Pages are minimal HTML; every interpolated value is escaped.
  """
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Capabilities, Config, Oidc}

  @cookie "claudette_oidc_state"

  def open(conn, %{"login_id" => login_id}) do
    with true <- Capabilities.enabled?(:oidc),
         {:ok, url, state} <- Oidc.open(login_id) do
      conn
      |> put_resp_cookie(@cookie, state,
        path: "/login/oidc",
        http_only: true,
        secure: true,
        same_site: "Lax",
        max_age: Config.timeout(:login_ttl_s)
      )
      |> redirect(external: url)
    else
      _ ->
        page(
          conn,
          410,
          "Sign-in link already used",
          "<p>This sign-in link was already opened. Start again from Claudette.</p>"
        )
    end
  end

  def callback(conn, params) do
    conn = fetch_cookies(conn)

    case Capabilities.enabled?(:oidc) && Oidc.callback(params, conn.cookies[@cookie]) do
      {:ok, login, csrf} ->
        confirm(conn, login, csrf)

      _ ->
        page(
          conn,
          400,
          "Sign-in failed",
          "<p>Sign-in did not complete. Start again from Claudette.</p>"
        )
    end
  end

  def approve(conn, params), do: decide(conn, params, :approve)
  def cancel(conn, params), do: decide(conn, params, :cancel)

  defp decide(conn, %{"login_id" => login_id} = params, decision) do
    conn = fetch_cookies(conn)

    case Oidc.decide(login_id, decision, params["csrf_token"], conn.cookies[@cookie]) do
      {:ok, :complete} ->
        conn
        |> delete_resp_cookie(@cookie, path: "/login/oidc")
        |> page(200, "Signed in", "<p>You are signed in. Return to Claudette.</p>")

      {:ok, :denied} ->
        conn
        |> delete_resp_cookie(@cookie, path: "/login/oidc")
        |> page(
          200,
          "Sign-in cancelled",
          "<p>Sign-in was cancelled. You can close this page.</p>"
        )

      _ ->
        page(conn, 400, "Sign-in failed", "<p>This sign-in request is no longer valid.</p>")
    end
  end

  defp confirm(conn, login, csrf) do
    id = h(login.id)
    token = h(csrf)

    body = """
    <p>Sign in to Claudette on <strong>#{h(login.device_name)}</strong>?</p>
    <p>Check that this code matches the one in the app: <strong>#{h(login.user_code)}</strong></p>
    <form method="post" action="/login/oidc/#{id}/approve">
      <input type="hidden" name="csrf_token" value="#{token}">
      <button type="submit">Approve</button>
    </form>
    <form method="post" action="/login/oidc/#{id}/cancel">
      <input type="hidden" name="csrf_token" value="#{token}">
      <button type="submit">Cancel</button>
    </form>
    """

    page(conn, 200, "Confirm sign-in", body)
  end

  @doc false
  def page(conn, status, title, body) do
    html = """
    <!DOCTYPE html>
    <html lang="en"><head><meta charset="utf-8"><title>#{h(title)}</title>
    <meta name="viewport" content="width=device-width, initial-scale=1"></head>
    <body><h1>#{h(title)}</h1>#{body}</body></html>
    """

    conn
    |> put_resp_header("cache-control", "no-store")
    |> put_resp_header(
      "content-security-policy",
      "default-src 'none'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'"
    )
    |> put_resp_header("x-frame-options", "DENY")
    |> put_resp_header("referrer-policy", "no-referrer")
    |> put_resp_content_type("text/html")
    |> send_resp(status, html)
  end

  defp h(value), do: value |> to_string() |> Plug.HTML.html_escape()
end
