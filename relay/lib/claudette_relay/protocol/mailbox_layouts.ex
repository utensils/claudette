defmodule ClaudetteRelay.Protocol.MailboxLayouts do
  @moduledoc """
  The mailbox's binary layouts (`relay/PROTOCOL.md` 21.2 and 21.5): an exact
  parser for the signed item header and for the upload framing, and the
  builder of the delivery framing.

  The relay reads only the header. It never opens a wrap or the body
  ciphertext; it slices them out and stores them as they came.
  """

  @header_prefix "claudette-relay\0mailbox-item\0v1\0"

  @min_bucket 65_536
  @max_bucket 8_388_608
  @wrap_bytes 80
  @signature_bytes 64

  @doc "The smallest body bucket (64 KiB)."
  def min_bucket, do: @min_bucket

  @doc "The largest body bucket (8 MiB)."
  def max_bucket, do: @max_bucket

  @doc "Whether `n` is a body bucket: a power of two from 64 KiB to 8 MiB (21.2)."
  def bucket?(n) when is_integer(n) and n >= @min_bucket and n <= @max_bucket,
    do: Bitwise.band(n, n - 1) == 0

  def bucket?(_), do: false

  @doc """
  21.2: parses a `mailbox_header` exactly. Rejects a wrong prefix, an origin
  over 255 bytes, an unknown `content_kind`, a `recipient_count` of 0 or over
  `max_recipients`, recipients out of ascending order or repeated, and any
  trailing byte. Returns `{:ok, map}` or `:error`.
  """
  def parse_header(
        <<@header_prefix, olen::unsigned-big-16, origin::binary-size(olen),
          item_id::binary-size(16), 1, sender_account_id::binary-size(16),
          sender_device_id::binary-size(32), created_at::unsigned-big-64,
          expires_at::unsigned-big-64, padded_size::unsigned-big-32, body_hash::binary-size(32),
          count::unsigned-big-16, recipients::binary>>,
        max_recipients
      )
      when olen <= 255 and count >= 1 and count <= max_recipients and
             byte_size(recipients) == count * 32 do
    ids = for <<id::binary-size(32) <- recipients>>, do: id

    if strictly_ascending?(ids) do
      {:ok,
       %{
         origin: origin,
         item_id: item_id,
         content_kind: 1,
         sender_account_id: sender_account_id,
         sender_device_id: sender_device_id,
         created_at: created_at,
         expires_at: expires_at,
         padded_size: padded_size,
         body_hash: body_hash,
         recipients: ids
       }}
    else
      :error
    end
  end

  def parse_header(_, _), do: :error

  defp strictly_ascending?([a, b | rest]) when a < b, do: strictly_ascending?([b | rest])
  defp strictly_ascending?([_, _ | _]), do: false
  defp strictly_ascending?(_), do: true

  @doc """
  21.5: splits an `item_upload` exactly. The body must be exactly
  `4 + header_len + 64 + 80 * recipient_count + padded_size` bytes. Returns
  `{:ok, %{header, parsed, signature, wraps, ciphertext}}`, with `wraps` in
  the header's recipient order, or `:error`.
  """
  def parse_upload(<<header_len::unsigned-big-32, rest::binary>>, max_recipients)
      when byte_size(rest) >= header_len do
    <<header::binary-size(^header_len), after_header::binary>> = rest

    with {:ok, parsed} <- parse_header(header, max_recipients),
         count = length(parsed.recipients),
         wraps_len = count * @wrap_bytes,
         true <-
           byte_size(after_header) == @signature_bytes + wraps_len + parsed.padded_size,
         <<signature::binary-size(@signature_bytes), wraps::binary-size(^wraps_len),
           ciphertext::binary>> <- after_header do
      {:ok,
       %{
         header: header,
         parsed: parsed,
         signature: signature,
         wraps: for(<<w::binary-size(@wrap_bytes) <- wraps>>, do: w),
         ciphertext: ciphertext
       }}
    else
      _ -> :error
    end
  end

  def parse_upload(_, _), do: :error

  @doc "21.5: the `item_delivery` for one device, as iodata."
  def delivery(
        header,
        <<_::binary-size(@signature_bytes)>> = signature,
        <<_::binary-size(@wrap_bytes)>> = wrap,
        ciphertext
      ) do
    [<<byte_size(header)::unsigned-big-32>>, header, signature, wrap, ciphertext]
  end
end
