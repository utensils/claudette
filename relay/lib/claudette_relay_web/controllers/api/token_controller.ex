defmodule ClaudetteRelayWeb.API.TokenController do
  @moduledoc "Token refresh and revocation (PROTOCOL.md 5.1) and device-signed operations (5.4)."
  use ClaudetteRelayWeb, :controller

  alias ClaudetteRelay.{Nonces, RateLimit, TokenOps, Tokens}
  alias ClaudetteRelay.Protocol.Encoding
  alias ClaudetteRelayWeb.Errors

  def refresh(conn, %{"refresh_token" => value}) when is_binary(value) do
    with :ok <- RateLimit.hit(:refresh_ip, conn.assigns.client_ip),
         {:ok, tokens} <- Tokens.refresh(value) do
      json(conn, tokens)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  def refresh(conn, _params), do: Errors.send_error(conn, :invalid_request)

  def revoke(conn, %{"scope" => "this_device"}) do
    json(conn, %{revoked: Tokens.revoke_this_device(conn.assigns.token)})
  end

  def revoke(conn, %{"scope" => "all_devices"} = params) do
    token = conn.assigns.token

    with {:ok, account_bin} <- Encoding.uuid_to_bin(token.account_id),
         {:ok, nonce} <- decode(params["nonce"], 32, :nonce_invalid),
         {:ok, sig} <- decode(params["signature"], 64, :signature_invalid),
         {:ok, count} <- TokenOps.revoke_all(token, account_bin, nonce, sig) do
      json(conn, %{revoked: count})
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  def revoke(conn, _params), do: Errors.send_error(conn, :invalid_request)

  # No token: answers for unknown devices too, so it reveals nothing (5.4).
  def nonce(conn, params) do
    with :ok <- RateLimit.hit(:token_nonce_ip, conn.assigns.client_ip),
         {:ok, account_id, _} <- account(params["account_id"]),
         {:ok, device_id} <- decode(params["device_id"], 32, :invalid_request) do
      nonce = Nonces.issue_token_op(account_id, device_id)

      json(conn, %{
        nonce: Encoding.b64(nonce),
        expires_in: ClaudetteRelay.Config.timeout(:token_nonce_ttl_s)
      })
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  def device(conn, params) do
    with :ok <- RateLimit.hit(:token_device_ip, conn.assigns.client_ip),
         {:ok, account_id, account_bin} <- account(params["account_id"]),
         {:ok, device_id} <- decode(params["device_id"], 32, :invalid_request),
         {:ok, nonce} <- decode(params["nonce"], 32, :nonce_invalid),
         {:ok, sig} <- decode(params["signature"], 64, :signature_invalid),
         {:ok, tokens} <- TokenOps.issue(account_id, account_bin, device_id, nonce, sig) do
      json(conn, tokens)
    else
      {:error, code} -> Errors.send_error(conn, code)
    end
  end

  defp account(value) do
    case Encoding.uuid_to_bin(value) do
      {:ok, bin} -> {:ok, value, bin}
      :error -> {:error, :invalid_request}
    end
  end

  defp decode(value, len, code) do
    case Encoding.decode_b64(value, len) do
      {:ok, bytes} -> {:ok, bytes}
      :error -> {:error, code}
    end
  end
end
