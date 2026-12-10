defmodule ClaudetteRelay.Protocol.Encoding do
  @moduledoc """
  Wire encodings from `relay/PROTOCOL.md` section 2.1.

  Byte strings travel as base64url without padding. Decoding is strict: no
  padding, only the base64url alphabet, canonical trailing bits, and (where the
  field has one) the exact decoded length. `Base.url_decode64/2` alone accepts
  padding and non-canonical trailing bits, so every decode is re-encoded and
  compared.
  """

  @doc "Encodes bytes as base64url without padding."
  def b64(bytes) when is_binary(bytes), do: Base.url_encode64(bytes, padding: false)

  @doc """
  Strictly decodes base64url without padding. With `len`, the decoded value
  must be exactly `len` bytes.
  """
  def decode_b64(value, len \\ nil)

  def decode_b64(value, len) when is_binary(value) do
    with {:ok, bytes} <- Base.url_decode64(value, padding: false),
         true <- b64(bytes) == value,
         true <- is_nil(len) or byte_size(bytes) == len do
      {:ok, bytes}
    else
      _ -> :error
    end
  end

  def decode_b64(_value, _len), do: :error

  @doc "Parses a lowercase hyphenated UUID string into its 16 bytes."
  def uuid_to_bin(value) when is_binary(value) do
    with true <- value == String.downcase(value),
         {:ok, bin} <- Ecto.UUID.dump(value) do
      {:ok, bin}
    else
      _ -> :error
    end
  end

  def uuid_to_bin(_value), do: :error

  @doc "Formats 16 bytes as a lowercase hyphenated UUID string."
  def bin_to_uuid(<<_::binary-size(16)>> = bin), do: Ecto.UUID.load!(bin)

  @doc "A new relay-generated id (UUIDv7), as a string."
  def new_id, do: Ecto.UUID.generate(version: 7)
end
