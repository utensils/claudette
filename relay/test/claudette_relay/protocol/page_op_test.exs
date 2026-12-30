defmodule ClaudetteRelay.Protocol.PageOpTest do
  @moduledoc "The page vectors of relay/PROTOCOL.md section 19 (phase 3), byte for byte."
  use ExUnit.Case, async: true

  alias ClaudetteRelay.Protocol.{Encoding, Keys, PageOp}
  alias ClaudetteRelay.TestDevice

  @origin "https://relay.example.com"
  @account Base.decode16!("0190F5A27C3E7B1A9D2E3F4A5B6C7D8E")
  @page_id :binary.copy(<<0x44>>, 16)
  @key :binary.copy(<<0x66>>, 32)
  @nonce :binary.copy(<<0x77>>, 12)
  @html "<!DOCTYPE html><html><head><title>Weekly report</title></head><body><p>Hello</p></body></html>"

  @blob_hex """
  01777777777777777777777777e12bef0484f3ce459dc6adb9f233a63e610a07
  7d063c72f32ac6d4095176c74f5491bd78af61557505858e893fb2ef5a903a1f
  e5a5ee5a81cb4d0d66b142325c13f1ccd629e1a221f400f647e502e345c55de2
  6f1f54b5de2a8ddfe1c4fe804681ce4ee6b8fba4e1fcb756646800
  """

  @publish_hex """
  636c617564657474652d72656c617900706167652d6f70007631000100196874
  7470733a2f2f72656c61792e6578616d706c652e636f6d444444444444444444
  44444444444444020190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bff3ce10be
  1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b0418e8e0
  000000010000019b28256ce00000007b535f13d2d7439d03832d169555ef7962
  8c069ead5f91bf46258583e1d8b983a4
  """

  @unpublish_hex """
  636c617564657474652d72656c617900706167652d6f70007631000300196874
  7470733a2f2f72656c61792e6578616d706c652e636f6d444444444444444444
  44444444444444020190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bff3ce10be
  1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b0419d340
  0000000100000000000000000000000000000000000000000000000000000000
  00000000000000000000000000000000
  """

  defp hex(s), do: s |> String.replace(~r/\s+/, "") |> Base.decode16!(case: :lower)
  defp b64!(s), do: s |> Encoding.decode_b64() |> elem(1)

  test "the link AAD and blob" do
    aad = PageOp.link_aad(1, @page_id)
    assert byte_size(aad) == 46

    assert aad ==
             hex(
               "636c617564657474652d72656c617900706167652d6c696e6b007631000144444444444444444444444444444444"
             )

    blob = hex(@blob_hex)
    assert byte_size(blob) == 123
    assert ClaudetteRelay.PageFixtures.seal(@html, @key, @page_id, @nonce) == blob

    assert Base.encode16(Keys.sha256(blob), case: :lower) ==
             "535f13d2d7439d03832d169555ef79628c069ead5f91bf46258583e1d8b983a4"

    <<1, nonce::binary-size(12), rest::binary>> = blob
    ct = binary_part(rest, 0, byte_size(rest) - 16)
    tag = binary_part(rest, byte_size(rest) - 16, 16)
    assert :crypto.crypto_one_time_aead(:aes_256_gcm, @key, nonce, ct, aad, tag, false) == @html
    assert Encoding.b64(@page_id) == "RERERERERERERERERERERA"
    assert Encoding.b64(@key) == "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY"
  end

  test "the publish operation is built, parsed and verifies under device A" do
    a = TestDevice.a()
    blob = hex(@blob_hex)
    op = hex(@publish_hex)
    assert byte_size(op) == 176
    assert byte_size(op) == PageOp.op_length(byte_size(@origin))

    fields = %{
      op: :publish,
      relay_origin: @origin,
      page_id: @page_id,
      mode: :private_link,
      account_id: @account,
      device_id: a.ed_pub,
      issued_at: 1_765_300_300_000,
      revision: 1,
      expires_at: 1_765_905_100_000,
      content_size: 123,
      content_hash: Keys.sha256(blob)
    }

    assert PageOp.build(fields) == op
    assert {:ok, ^fields} = PageOp.parse(op)

    sig =
      b64!(
        "HgKfQzjidJTefXLZ2VCYR_VLKpnQjw4_7I29-74Gnon570egBqfTQCx74FloXpR1DUwnn7mBnVfJO25GVQi4Cg"
      )

    assert TestDevice.sign(a, op) == sig
    assert Keys.verify(op, sig, a.ed_pub)
    refute Keys.verify(op, sig, TestDevice.b().ed_pub)

    upload = PageOp.frame(op, sig, blob)
    assert {:ok, ^op, ^fields, ^sig, ^blob} = PageOp.parse_upload(upload)
  end

  test "the unpublish operation verifies under device A" do
    a = TestDevice.a()
    op = hex(@unpublish_hex)
    assert byte_size(op) == 176

    assert {:ok, %{op: :unpublish, revision: 1, expires_at: 0, content_size: 0} = f} =
             PageOp.parse(op)

    assert f.content_hash == <<0::256>>
    assert f.issued_at == 1_765_300_360_000

    sig =
      b64!(
        "4zCsAySyWkVc82piCurNjk88JXwhU-Ptb3P0aN_LMpXk1rnM_-al-8nS5v15M_fFpk1cEG735lB6TLD_cF6tCg"
      )

    assert Keys.verify(op, sig, a.ed_pub)
    assert TestDevice.sign(a, op) == sig
  end

  test "parsing is exact" do
    op = hex(@publish_hex)
    sig = :binary.copy(<<0>>, 64)

    assert PageOp.parse(op <> <<0>>) == :error
    assert PageOp.parse(binary_part(op, 0, 175)) == :error
    # An unknown op or mode.
    assert PageOp.parse(put_byte(op, 27, 4)) == :error
    assert PageOp.parse(put_byte(op, 27 + 1 + 2 + 25 + 16, 3)) == :error
    # Another prefix.
    assert PageOp.parse(put_byte(op, 0, ?C)) == :error
    # An origin over 255 bytes.
    long = String.duplicate("a", 256)

    assert PageOp.parse(
             PageOp.build(%{
               op: :publish,
               relay_origin: long,
               page_id: @page_id,
               mode: :public,
               account_id: @account,
               device_id: <<0::256>>,
               issued_at: 0,
               revision: 1,
               expires_at: 1,
               content_size: 1,
               content_hash: <<0::256>>
             })
           ) == :error

    # Framing: a short signature or an op_len that does not match.
    assert PageOp.parse_upload(<<byte_size(op)::32>> <> op <> binary_part(sig, 0, 63)) == :error
    assert PageOp.parse_upload(<<byte_size(op) + 1::32>> <> op <> sig) == :error
    assert PageOp.parse_upload(<<1::32, 0>>) == :error
    assert PageOp.parse_upload(<<>>) == :error
  end

  defp put_byte(bin, at, value) do
    <<head::binary-size(^at), _, tail::binary>> = bin
    head <> <<value>> <> tail
  end
end
