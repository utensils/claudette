defmodule ClaudetteRelay.Push.ApnsKey do
  @moduledoc """
  Checks the operator's APNs auth key before anything else sees it.

  Pigeon accepts any text that holds exactly one PEM block and only finds
  out later, inside its own processes, that a key cannot sign ES256. Both
  failures print key material outside `:logger`, where
  `ClaudetteRelay.Push.LogRedaction` cannot reach it:

    * a file with two blocks (`openssl ecparam -genkey` without `-noout`, or
      a key with a certificate appended) fails Pigeon's start with a
      `CaseClauseError` that carries the decoded key, which the boot failure
      prints to stderr;
    * an RSA key, or an EC key on another curve, crashes `Pigeon.APNS.Token`
      on every wake, which in a release soon halts the node.

  `validate/1` accepts exactly one unencrypted `PRIVATE KEY` (PKCS#8, the
  `.p8` file from Apple) or `EC PRIVATE KEY` block on P-256 that signs and
  verifies a test ES256 token through Joken and JOSE, as Pigeon will. It
  answers with the key re-encoded as that one block, which is what the
  dispatchers get. Its error messages never include any part of the key.
  """

  # secp256r1 (P-256), the only curve ES256 uses.
  @p256 {1, 2, 840, 10045, 3, 1, 7}

  @doc "`{:ok, pem}` with the key as one canonical block, or `{:error, message}`."
  @spec validate(binary | nil) :: {:ok, binary} | {:error, String.t()}
  def validate(pem) when is_binary(pem) do
    with {:ok, entry} <- one_block(pem),
         :ok <- p256(entry),
         canonical = :public_key.pem_encode([entry]),
         :ok <- signs(canonical) do
      {:ok, canonical}
    end
  end

  def validate(_), do: {:error, "the APNs key is missing"}

  @doc "Like `validate/1`, but raises a message without any part of the key."
  def validate!(pem) do
    case validate(pem) do
      {:ok, canonical} -> canonical
      {:error, message} -> raise message
    end
  end

  defp one_block(pem) do
    case safely(fn -> :public_key.pem_decode(pem) end) do
      {:ok, [{type, der, :not_encrypted} = entry]}
      when type in [:PrivateKeyInfo, :ECPrivateKey] and is_binary(der) ->
        {:ok, entry}

      {:ok, [{_, _, :not_encrypted}]} ->
        {:error, "the APNs key is not an EC private key (use the .p8 file from Apple)"}

      {:ok, [_]} ->
        {:error, "the APNs key is encrypted (use the .p8 file from Apple as downloaded)"}

      {:ok, []} ->
        {:error, "the APNs key is not a PEM private key (the .p8 file from Apple)"}

      {:ok, _several} ->
        {:error,
         "the APNs key file holds more than one PEM block; it must hold only the private key (the .p8 file from Apple)"}

      :error ->
        {:error, "the APNs key is not a PEM private key (the .p8 file from Apple)"}
    end
  end

  defp p256(entry) do
    case safely(fn -> :public_key.pem_entry_decode(entry) end) do
      {:ok, {:ECPrivateKey, _, _, {:namedCurve, @p256}, _, _}} ->
        :ok

      {:ok, {:ECPrivateKey, _, _, _, _, _}} ->
        {:error, "the APNs key is not on the P-256 curve (use the .p8 file from Apple)"}

      {:ok, _} ->
        {:error, "the APNs key is not an EC private key (use the .p8 file from Apple)"}

      :error ->
        {:error, "the APNs key could not be read (use the .p8 file from Apple)"}
    end
  end

  # The same signer Pigeon builds (Pigeon.APNS.Token), on a throwaway claim.
  defp signs(pem) do
    signer = fn -> Joken.Signer.create("ES256", %{"pem" => pem}, %{"kid" => "check"}) end

    result =
      safely(fn ->
        signer = signer.()
        {:ok, token, _} = Joken.generate_and_sign(%{}, %{"iss" => "check"}, signer)
        {:ok, %{"iss" => "check"}} = Joken.verify(token, signer)
        :ok
      end)

    case result do
      {:ok, :ok} -> :ok
      _ -> {:error, "the APNs key could not sign a test token (use the .p8 file from Apple)"}
    end
  end

  # Runs `fun`, turning any failure into `:error`: exceptions and exits here
  # may carry the decoded key, so none of them is kept or re-raised.
  defp safely(fun) do
    {:ok, fun.()}
  rescue
    _ -> :error
  catch
    _, _ -> :error
  end
end
