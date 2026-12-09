defmodule ClaudetteRelayWeb.API.LoginController do
  @moduledoc "Sign-in: invite codes (PROTOCOL.md 5.2) and OIDC start and poll (5.3)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Accounts, Capabilities, Oidc, RateLimit}
  alias ClaudetteRelayWeb.Errors

  def invite(conn, params) do
    ip = conn.assigns.client_ip

    with :ok <- feature(:invite_codes),
         :ok <- login_limits(ip),
         :ok <- RateLimit.code_block(ip),
         {:ok, result} <- redeem(params, ip) do
      json(conn, result)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  defp redeem(%{"code" => code, "display_name" => name}, ip) when is_binary(code) do
    case Accounts.redeem_invite(code, name) do
      {:error, error} when error in [:invalid_invite, :invite_expired] ->
        RateLimit.code_failed(ip)
        {:error, error}

      other ->
        other
    end
  end

  defp redeem(%{"code" => code}, ip) when is_binary(code),
    do: redeem(%{"code" => code, "display_name" => nil}, ip)

  defp redeem(_params, _ip), do: {:error, :invalid_request}

  def oidc_start(conn, params) do
    with :ok <- feature(:oidc),
         :ok <- login_limits(conn.assigns.client_ip),
         {:ok, result} <- Oidc.start(params["device_name"]) do
      json(conn, result)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  def poll(conn, params) do
    with :ok <- feature(:oidc),
         {:ok, result} <- Oidc.poll(params["login_id"], params["poll_secret"]) do
      json(conn, result)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  defp feature(name),
    do: if(Capabilities.enabled?(name), do: :ok, else: {:error, :feature_disabled})

  @doc false
  def login_limits(ip), do: RateLimit.hit_all(login_ip_minute: ip, login_ip_hour: ip)
end
