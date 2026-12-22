defmodule ClaudetteRelay.TokenOps do
  @moduledoc """
  Device-signed token operations (PROTOCOL.md 5.4): an active device gets
  fresh tokens, or revokes every device's tokens, with its device key alone.
  """

  alias ClaudetteRelay.{Config, Devices, Nonces, RateLimit, Repo, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.Schemas.Token

  @doc """
  op 1: consumes the nonce, checks the device is active in the account's
  current log, verifies the signature, then applies the per-device limit
  (which counts only verified calls) and issues a new refresh family, revoking
  the device's other families.
  """
  def issue(account_id, account_bin, device_id, nonce, sig) do
    # The nonce is consumed whatever happens next, so outside the
    # transaction; the rest runs under the account share lock, so a
    # revocation in progress finishes first (or waits for this issue).
    with :ok <- consume_nonce(account_id, device_id, nonce) do
      Repo.transaction(fn ->
        Tokens.lock_account_shared(account_id)

        with :ok <- active(account_id, device_id),
             :ok <- verify(1, account_bin, device_id, nonce, sig),
             :ok <- RateLimit.hit(:token_device_device, device_id) do
          family_id = Encoding.new_id()
          tokens = Tokens.issue_pair(account_id, device_id, family_id)
          Tokens.revoke_device_except(account_id, device_id, family_id)
          tokens
        else
          {:error, code} -> Repo.rollback(code)
        end
      end)
    end
  end

  @doc "op 2: revokes every token of the account, the caller's included (5.1)."
  def revoke_all(%Token{account_id: account_id, device_id: device_id}, account_bin, nonce, sig)
      when is_binary(device_id) do
    with :ok <- consume_nonce(account_id, device_id, nonce),
         :ok <- active(account_id, device_id),
         :ok <- verify(2, account_bin, device_id, nonce, sig) do
      {:ok, Tokens.revoke_account(account_id)}
    end
  end

  def revoke_all(%Token{}, _account_bin, _nonce, _sig), do: {:error, :pre_enrolment_only}

  defp consume_nonce(account_id, device_id, nonce) do
    case Nonces.consume("token_op", nonce) do
      {:ok, %{account_id: ^account_id, device_id: ^device_id}} -> :ok
      _ -> {:error, :nonce_invalid}
    end
  end

  defp active(account_id, device_id) do
    case Devices.active_device(device_id) do
      %{account_id: ^account_id} -> :ok
      _ -> {:error, :device_revoked}
    end
  end

  defp verify(op, account_bin, device_id, nonce, sig) do
    msg = Layouts.token_op(op, Config.origin(), nonce, account_bin, device_id)
    if Keys.verify(msg, sig, device_id), do: :ok, else: {:error, :signature_invalid}
  end
end
