defmodule ClaudetteRelayWeb.API.EnrolmentController do
  @moduledoc "Enrolment over HTTPS (PROTOCOL.md 6.4): sign-in enrolment, ticket redeem, poll."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Enrolments, RateLimit}
  alias ClaudetteRelayWeb.API.LoginController
  alias ClaudetteRelayWeb.Errors

  def create(conn, params) do
    case Enrolments.create_signin(conn.assigns.token, params) do
      {:ok, result} -> json(conn, result)
      {:error, code} -> error(conn, code)
    end
  end

  # 6.4 answers a bad enrolment request signature with 400, not 403.
  defp error(conn, :signature_invalid), do: Errors.send_error(conn, :signature_invalid, 400)
  defp error(conn, code), do: Errors.send_error(conn, code)

  def redeem(conn, params) do
    ip = conn.assigns.client_ip

    with :ok <- LoginController.login_limits(ip),
         {:ok, result} <- Enrolments.redeem(params, ip) do
      json(conn, result)
    else
      {:error, code} -> error(conn, code)
    end
  end

  def poll(conn, params) do
    with :ok <- RateLimit.hit(:enrolment_poll_ip, conn.assigns.client_ip),
         {:ok, result} <- Enrolments.poll(params["enrolment_id"], params["poll_secret"]) do
      json(conn, result)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end
end
