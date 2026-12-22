defmodule ClaudetteRelay.TestMailbox do
  @moduledoc """
  Builds mailbox items (PROTOCOL.md 21.2, 21.5) the way a sending client
  would, as far as the relay can tell: a signed header, random 80-byte wraps
  and a random ciphertext of the bucket size. The relay never opens either,
  so they need not be real.
  """

  alias ClaudetteRelay.Protocol.Layouts
  alias ClaudetteRelay.TestDevice

  @doc """
  A `mailbox_header` (21.2). `fields`: `:origin`, `:item_id` (16 bytes),
  `:sender_account` (16 bytes), `:sender_device` (32 bytes), `:created_at`,
  `:expires_at`, `:padded_size`, `:body_hash`, `:recipients` (32-byte ids,
  used in the order given), and optionally `:content_kind`.
  """
  def header(fields) do
    recipients = fields.recipients

    Layouts.prefix("mailbox-item") <>
      Layouts.str16(fields.origin) <>
      fields.item_id <>
      <<Map.get(fields, :content_kind, 1)>> <>
      fields.sender_account <>
      fields.sender_device <>
      <<fields.created_at::unsigned-big-64, fields.expires_at::unsigned-big-64,
        fields.padded_size::unsigned-big-32>> <>
      fields.body_hash <>
      <<length(recipients)::unsigned-big-16>> <> Enum.join(recipients)
  end

  @doc "An `item_upload` (21.5)."
  def frame(header, signature, wraps, ciphertext),
    do:
      <<byte_size(header)::unsigned-big-32>> <>
        header <> signature <> Enum.join(wraps) <> ciphertext

  @doc """
  A whole item from `sender` (a `TestDevice`) of `account_id` to the 32-byte
  `recipients`. Options override any header field (`:item_id` as a UUID
  string), plus `:ciphertext`, `:sort` (default true), `:sign_with` and
  `:header_fun` (applied to the header before signing). Returns a map with
  `:body`, `:item_id`, `:header`, `:signature`, `:wraps` and `:ciphertext`.
  """
  def item(sender, account_id, recipients, opts \\ []) do
    now = System.system_time(:millisecond)
    created_at = Keyword.get(opts, :created_at, now)
    padded_size = Keyword.get(opts, :padded_size, 65_536)

    ciphertext =
      Keyword.get_lazy(opts, :ciphertext, fn -> :crypto.strong_rand_bytes(padded_size) end)

    item_id = Keyword.get_lazy(opts, :item_id, &Ecto.UUID.generate/0)
    recipients = if Keyword.get(opts, :sort, true), do: Enum.sort(recipients), else: recipients

    fields = %{
      origin: Keyword.get(opts, :origin, ClaudetteRelay.Config.origin()),
      item_id: Ecto.UUID.dump!(item_id),
      sender_account:
        Keyword.get_lazy(opts, :sender_account, fn -> Ecto.UUID.dump!(account_id) end),
      sender_device: Keyword.get(opts, :sender_device, sender.ed_pub),
      created_at: created_at,
      expires_at: Keyword.get(opts, :expires_at, created_at + 7 * 86_400_000),
      padded_size: padded_size,
      body_hash: Keyword.get(opts, :body_hash, :crypto.hash(:sha256, ciphertext)),
      recipients: recipients,
      content_kind: Keyword.get(opts, :content_kind, 1)
    }

    header = Keyword.get(opts, :header_fun, & &1).(header(fields))
    signature = TestDevice.sign(Keyword.get(opts, :sign_with, sender), header)
    wraps = Enum.map(recipients, fn _ -> :crypto.strong_rand_bytes(80) end)

    %{
      body: frame(header, signature, wraps, ciphertext),
      item_id: item_id,
      header: header,
      signature: signature,
      wraps: wraps,
      ciphertext: ciphertext,
      recipients: recipients
    }
  end
end
