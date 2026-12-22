defmodule ClaudetteRelay.Protocol.PageOp do
  @moduledoc """
  The signed page operation and its upload framing (PROTOCOL.md 22.5), and
  the associated data of a private-link blob (22.4).

      page_op = prefix("page-op") || op u8 || relay_origin str16
             || page_id bytes[16] || mode u8 || account_id uuid
             || device_id bytes[32] || issued_at ts_ms || revision u32
             || expires_at ts_ms || content_size u32 || content_hash bytes[32]

      page_upload = op_len u32 || page_op || signature bytes[64] || content

  Parsing is exact: a wrong prefix, an unknown `op` or `mode`, an origin over
  255 bytes, a length that does not add up, or any trailing byte is refused.
  """

  alias ClaudetteRelay.Protocol.Layouts

  @prefix Layouts.prefix("page-op")
  @link_prefix Layouts.prefix("page-link")
  @max_origin 255
  # The fixed part of page_op, without the origin's bytes.
  @fixed 27 + 1 + 2 + 16 + 1 + 16 + 32 + 8 + 4 + 8 + 4 + 32

  @ops %{1 => :publish, 2 => :republish, 3 => :unpublish}
  @modes %{1 => :public, 2 => :private_link}

  @doc "The length of a `page_op` with an origin of `origin_len` bytes."
  def op_length(origin_len), do: @fixed + origin_len

  @doc "The largest `page_op` a parser accepts."
  def max_op_length, do: op_length(@max_origin)

  @doc "The wire byte of a mode atom."
  def mode_byte(:public), do: 1
  def mode_byte(:private_link), do: 2

  @doc "The mode atom of a stored mode byte."
  def mode_name(byte), do: Map.fetch!(@modes, byte)

  @doc "Builds a `page_op` (the relay never signs one; for tests and vectors)."
  def build(%{} = f) do
    @prefix <>
      <<Map.fetch!(%{publish: 1, republish: 2, unpublish: 3}, f.op)>> <>
      Layouts.str16(f.relay_origin) <>
      <<f.page_id::binary-size(16), mode_byte(f.mode), f.account_id::binary-size(16),
        f.device_id::binary-size(32), f.issued_at::unsigned-big-64, f.revision::unsigned-big-32,
        f.expires_at::unsigned-big-64, f.content_size::unsigned-big-32,
        f.content_hash::binary-size(32)>>
  end

  @doc "Frames an upload: `op_len || page_op || signature || content`."
  def frame(page_op, <<_::binary-size(64)>> = signature, content),
    do: <<byte_size(page_op)::unsigned-big-32>> <> page_op <> signature <> content

  @doc """
  Splits an upload into `{page_op_bytes, fields, signature, content}`, or
  `:error`. `content` must be exactly `content_size` bytes long; a mismatch is
  reported by the caller as part of the content rules, so here it is only
  returned.
  """
  def parse_upload(<<op_len::unsigned-big-32, rest::binary>>)
      when op_len >= @fixed and op_len <= @fixed + @max_origin and byte_size(rest) >= op_len + 64 do
    <<page_op::binary-size(^op_len), signature::binary-size(64), content::binary>> = rest

    case parse(page_op) do
      {:ok, fields} -> {:ok, page_op, fields, signature, content}
      :error -> :error
    end
  end

  def parse_upload(_), do: :error

  @doc "Parses a `page_op` exactly."
  def parse(
        <<@prefix, op, origin_len::unsigned-big-16, origin::binary-size(origin_len),
          page_id::binary-size(16), mode, account_id::binary-size(16), device_id::binary-size(32),
          issued_at::unsigned-big-64, revision::unsigned-big-32, expires_at::unsigned-big-64,
          content_size::unsigned-big-32, content_hash::binary-size(32)>>
      )
      when is_map_key(@ops, op) and is_map_key(@modes, mode) and origin_len <= @max_origin do
    if String.valid?(origin) do
      {:ok,
       %{
         op: Map.fetch!(@ops, op),
         relay_origin: origin,
         page_id: page_id,
         mode: Map.fetch!(@modes, mode),
         account_id: account_id,
         device_id: device_id,
         issued_at: issued_at,
         revision: revision,
         expires_at: expires_at,
         content_size: content_size,
         content_hash: content_hash
       }}
    else
      :error
    end
  end

  def parse(_), do: :error

  @doc "22.4: the 46-byte associated data of a private-link blob."
  def link_aad(version, <<_::binary-size(16)>> = page_id),
    do: @link_prefix <> <<version>> <> page_id
end
