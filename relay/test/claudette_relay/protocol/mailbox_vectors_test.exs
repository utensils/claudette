defmodule ClaudetteRelay.Protocol.MailboxVectorsTest do
  @moduledoc """
  The mailbox vectors of relay/PROTOCOL.md section 19 ("Phase 3 vectors"):
  device C, the header from A to B and C with A's signature and its hash,
  and the body ciphertext, rebuilt with OTP's ChaCha20-Poly1305 so its hash
  matches the signed `body_hash`. The relay never opens a body or a wrap;
  the wraps here only check the framing.
  """
  use ExUnit.Case, async: true

  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts, MailboxLayouts}
  alias ClaudetteRelay.{TestDevice, TestMailbox}

  @origin "https://relay.example.com"

  defp hex(s), do: s |> String.replace(~r/\s+/, "") |> Base.decode16!(case: :lower)
  defp uuid!(s), do: s |> Encoding.uuid_to_bin() |> elem(1)

  @document_body """
      0190f5a800007000800000000000000200000003000d5765656b6c7920726570
      6f727400154e756d6265727320666f7220746865207765656b2e020006726570
      6f727400067765656b6c79024dd07b14e95feb9eceb34c961364913d9b39db11
      3a812dea243081c57450220000005e3c21444f43545950452068746d6c3e3c68
      746d6c3e3c686561643e3c7469746c653e5765656b6c79207265706f72743c2f
      7469746c653e3c2f686561643e3c626f64793e3c703e48656c6c6f3c2f703e3c
      2f626f64793e3c2f68746d6c3e
  """

  @body_aad """
      636c617564657474652d72656c6179006d61696c626f782d626f647900763100
      001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
      007000800000000000000103a107bff3ce10be1d70dd18e74bc09967e4d6309b
      a50d5f1ddc8664125531b8
  """

  @header """
      636c617564657474652d72656c6179006d61696c626f782d6974656d00763100
      001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
      0070008000000000000001010190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bf
      f3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b
      041762400000019b2823e640000100002a283c6792b89444e95590d3339faa16
      8356c3beabf45755d87c4fda6055598000022543b92ff1095511476adc8369db
      6ddc933665a11978dda1404ee1066ca9559dcd14b37f956e953194ff7fb73b3d
      81dcc561d61a7538094b7c3e1a643ee5f3aa
  """

  @wrap_b "0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f2023216578ff4f899dcb17fb70a36f1664207ebdb05a1cb62ac2d8a49cc53e4146d460e259e404a6acb5518dc9126f9ec7"
  @wrap_c "7b0d47d93427f8311160781c7c733fd89f88970aef490d8aa0ee19a4cb8a1b149d777a97e252447372be699278a67f6caf939fd9489a2912d763b164295b8e7d8af1e584eb388a833406fb0c1e25260f"

  setup_all do
    a = TestDevice.a()
    b = TestDevice.b()
    c = TestDevice.c()

    padded = <<205::unsigned-big-32>> <> hex(@document_body)
    padded = padded <> :binary.copy(<<0>>, 65_520 - byte_size(padded))

    {ct, tag} =
      :crypto.crypto_one_time_aead(
        :chacha20_poly1305,
        :binary.copy(<<0x11>>, 32),
        <<0::96>>,
        padded,
        hex(@body_aad),
        true
      )

    %{a: a, b: b, c: c, ciphertext: ct <> tag}
  end

  test "device C", %{c: c} do
    assert c.ed_pub == hex("cd14b37f956e953194ff7fb73b3d81dcc561d61a7538094b7c3e1a643ee5f3aa")
    assert c.device_id == "zRSzf5VulTGU_3-3Oz2B3MVh1hp1OAlLfD4aZD7l86o"
    assert c.x_pub == hex("605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c")

    assert Encoding.b64(TestDevice.binding_sig(c)) ==
             "rc9bV4tzXODkq5IkGu9t333PDeET5fsGQExgnW5e0mzOIuul9Kt1cBmIqGBlTcl9gCNPcfy5taZ3KJWuugbGBA"

    assert Layouts.fingerprint(c.ed_pub) == "18471 19525 54650 81840 12110 65973"
  end

  test "the body ciphertext and its hash", %{a: a, ciphertext: ct} do
    assert hex(@body_aad) ==
             Layouts.prefix("mailbox-body") <>
               Layouts.str16(@origin) <> uuid!("0190f5a8-0000-7000-8000-000000000001") <> a.ed_pub

    assert byte_size(ct) == 65_536

    assert binary_part(ct, 0, 32) ==
             hex("a5bc975b780966f1c74238026a2f173ea13130040c390df33b659d0354f27ec2")

    assert binary_part(ct, 65_520, 16) == hex("1997385a105e0e804c2a81f1776ea238")

    assert Keys.sha256(ct) ==
             hex("2a283c6792b89444e95590d3339faa168356c3beabf45755d87c4fda60555980")
  end

  test "the header, A's signature and the header hash", %{a: a, b: b, c: c, ciphertext: ct} do
    header = hex(@header)
    assert byte_size(header) == 242

    built =
      TestMailbox.header(%{
        origin: @origin,
        item_id: uuid!("0190f5a8-0000-7000-8000-000000000001"),
        sender_account: uuid!("0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e"),
        sender_device: a.ed_pub,
        created_at: 1_765_300_200_000,
        expires_at: 1_765_905_000_000,
        padded_size: 65_536,
        body_hash: Keys.sha256(ct),
        recipients: [b.ed_pub, c.ed_pub]
      })

    assert built == header

    assert {:ok, parsed} = MailboxLayouts.parse_header(header, 256)
    assert parsed.origin == @origin
    assert parsed.item_id == uuid!("0190f5a8-0000-7000-8000-000000000001")
    assert parsed.sender_account_id == uuid!("0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e")
    assert parsed.sender_device_id == a.ed_pub
    assert parsed.created_at == 1_765_300_200_000
    assert parsed.expires_at == 1_765_905_000_000
    assert parsed.padded_size == 65_536
    assert parsed.recipients == [b.ed_pub, c.ed_pub]

    signature = TestDevice.sign(a, header)

    assert Encoding.b64(signature) ==
             "Hgjqmh7ViMb1xvrPCixCrctx4ypBvi5nyxAcDgJ5SosenoIizsMArY2Wg-BzlWkz8EwGQ7M4iWZ-WumpeSqjCw"

    assert Keys.verify(header, signature, a.ed_pub)
    refute Keys.verify(header, signature, b.ed_pub)

    assert Keys.sha256(header) ==
             hex("e233994c9408c928c78613979508d3f7122b8a431dcdc792de402233a26fb142")
  end

  test "the wrap prologue starts with the vector's header hash", %{a: a, b: b} do
    prologue =
      Layouts.prefix("mailbox-wrap") <>
        Layouts.str16(@origin) <>
        uuid!("0190f5a8-0000-7000-8000-000000000001") <>
        a.ed_pub <> b.ed_pub <> Keys.sha256(hex(@header))

    assert prologue ==
             hex("""
             636c617564657474652d72656c6179006d61696c626f782d7772617000763100
             001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
             007000800000000000000103a107bff3ce10be1d70dd18e74bc09967e4d6309b
             a50d5f1ddc8664125531b82543b92ff1095511476adc8369db6ddc933665a119
             78dda1404ee1066ca9559de233994c9408c928c78613979508d3f7122b8a431d
             cdc792de402233a26fb142
             """)
  end

  test "upload and delivery framing", %{a: a, ciphertext: ct} do
    header = hex(@header)
    signature = TestDevice.sign(a, header)
    wraps = [hex(@wrap_b), hex(@wrap_c)]
    upload = TestMailbox.frame(header, signature, wraps, ct)

    assert {:ok, up} = MailboxLayouts.parse_upload(upload, 256)
    assert up.header == header
    assert up.signature == signature
    assert up.wraps == wraps
    assert up.ciphertext == ct

    # A short or long body, or a header_len that disagrees, is refused.
    assert MailboxLayouts.parse_upload(upload <> <<0>>, 256) == :error

    assert MailboxLayouts.parse_upload(binary_part(upload, 0, byte_size(upload) - 1), 256) ==
             :error

    <<_::32, rest::binary>> = upload
    assert MailboxLayouts.parse_upload(<<243::32>> <> rest, 256) == :error
    assert MailboxLayouts.parse_upload(<<241::32>> <> rest, 256) == :error

    # The recipient cap is the parser's (21.10).
    assert MailboxLayouts.parse_upload(upload, 1) == :error

    delivery = IO.iodata_to_binary(MailboxLayouts.delivery(header, signature, hex(@wrap_c), ct))
    assert delivery == <<242::32>> <> header <> signature <> hex(@wrap_c) <> ct
  end

  test "the header parser refuses malformed headers", %{ciphertext: _} do
    header = hex(@header)
    assert MailboxLayouts.parse_header(header <> <<0>>, 256) == :error

    # content_kind is byte 32 + 2 + 25 + 16 = 75.
    <<pre::binary-size(75), _kind, post::binary>> = header
    assert MailboxLayouts.parse_header(pre <> <<2>> <> post, 256) == :error

    # Recipients swapped (out of order) and repeated.
    <<fixed::binary-size(178), r1::binary-size(32), r2::binary-size(32)>> = header
    assert MailboxLayouts.parse_header(fixed <> r2 <> r1, 256) == :error
    assert MailboxLayouts.parse_header(fixed <> r1 <> r1, 256) == :error

    # recipient_count 0.
    <<fixed0::binary-size(176), _count::16, _::binary>> = header
    assert MailboxLayouts.parse_header(fixed0 <> <<0::16>>, 256) == :error
  end

  test "buckets" do
    for n <- [65_536, 131_072, 262_144, 524_288, 1_048_576, 2_097_152, 4_194_304, 8_388_608],
        do: assert(MailboxLayouts.bucket?(n))

    for n <- [0, 32_768, 65_535, 65_537, 100_000, 16_777_216],
        do: refute(MailboxLayouts.bucket?(n))
  end
end
