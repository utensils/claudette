defmodule ClaudetteRelay.Protocol.KeysTest do
  use ExUnit.Case, async: true

  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.TestDevice

  describe "strict base64url (2.1)" do
    test "accepts canonical unpadded values of the right length" do
      assert {:ok, <<0>>} = Encoding.decode_b64("AA")
      assert {:ok, <<_::binary-size(32)>>} = Encoding.decode_b64(String.duplicate("A", 43), 32)
    end

    test "rejects padding, the standard alphabet, non-canonical bits and wrong lengths" do
      assert :error = Encoding.decode_b64("AA==")
      assert :error = Encoding.decode_b64("AB")
      assert :error = Encoding.decode_b64("+/8")
      assert :error = Encoding.decode_b64(String.duplicate("A", 43), 31)
      assert :error = Encoding.decode_b64(nil)
    end

    test "uuids are lowercase hyphenated" do
      assert {:ok, <<_::128>>} = Encoding.uuid_to_bin("0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e")
      assert :error = Encoding.uuid_to_bin("0190F5A2-7C3E-7B1A-9D2E-3F4A5B6C7D8E")
      assert :error = Encoding.uuid_to_bin("not-a-uuid")
    end
  end

  describe "weak keys (4.1)" do
    test "every small-order encoding is weak, with either sign bit" do
      for enc <- Keys.small_order_encodings() do
        <<head::binary-size(31), last>> = enc
        assert Keys.weak_ed25519?(enc)
        assert Keys.weak_ed25519?(<<head::binary, Bitwise.bor(last, 0x80)>>)
      end
    end

    test "the small-order table maps to low-order X25519 points" do
      # Independent check of the libsodium table: an Edwards y maps to the
      # Montgomery u = (1 + y) / (1 - y) mod p, and a small-order point maps to
      # a low-order u, which OpenSSL refuses to use. y = 1 (the identity) has
      # no u; y = -1 maps to u = 0.
      p = Integer.pow(2, 255) - 19

      for enc <- Keys.small_order_encodings() do
        y = rem(:binary.decode_unsigned(enc, :little), p)

        if y != 1 do
          inv = :crypto.mod_pow(rem(1 - y + p, p), p - 2, p) |> :binary.decode_unsigned()
          u = rem((1 + y) * inv, p)
          assert Keys.weak_x25519?(<<u::little-256>>), Base.encode16(enc)
        end
      end
    end

    test "a real key is not weak" do
      a = TestDevice.a()
      refute Keys.weak_ed25519?(a.ed_pub)
      refute Keys.weak_x25519?(a.x_pub)
    end

    test "a non-contributory X25519 key is weak" do
      assert Keys.weak_x25519?(<<0::256>>)
      assert Keys.weak_x25519?(<<1::little-256>>)
    end

    test "verify refuses a weak key even for a signature OpenSSL would accept" do
      # The identity point: any (R = identity, s = 0) signature verifies under
      # a cofactored or lax check. The weak-key check rejects it first.
      identity = <<1::little-256>>
      sig = <<1::little-256, 0::256>>
      refute Keys.verify("anything", sig, identity)
    end

    test "verify never raises on malformed input" do
      refute Keys.verify("m", <<0::512>>, <<1, 2>>)
      refute Keys.verify("m", <<1>>, TestDevice.a().ed_pub)
    end

    test "verify rejects a signature by another key" do
      a = TestDevice.a()
      b = TestDevice.b()
      refute Keys.verify("m", TestDevice.sign(b, "m"), a.ed_pub)
      assert Keys.verify("m", TestDevice.sign(a, "m"), a.ed_pub)
    end
  end

  describe "record parsing (6.2, 6.3 rule 1)" do
    setup do
      %{a: TestDevice.a(), account: Ecto.UUID.bingenerate()}
    end

    test "rejects trailing bytes, unknown types and bad names", %{a: a, account: account} do
      record = TestDevice.add_record(a, a, account, 0)
      assert {:ok, _} = Layouts.parse_device_record(record)
      assert :error = Layouts.parse_device_record(record <> <<0>>)

      <<pre::binary-size(33), _type, rest::binary>> = record
      assert :error = Layouts.parse_device_record(pre <> <<3>> <> rest)

      bad_name = %{a | name: <<0xFF, 0xFE>>}
      assert :error = Layouts.parse_device_record(TestDevice.add_record(a, bad_name, account, 0))

      long_name = %{a | name: String.duplicate("x", 65)}
      assert :error = Layouts.parse_device_record(TestDevice.add_record(a, long_name, account, 0))

      assert :error =
               Layouts.parse_device_record(String.replace(record, "v1", "v2", global: false))
    end
  end
end
