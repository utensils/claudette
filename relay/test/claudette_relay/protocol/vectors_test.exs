defmodule ClaudetteRelay.Protocol.VectorsTest do
  @moduledoc "Every test vector of relay/PROTOCOL.md section 19, byte for byte."
  use ExUnit.Case, async: true

  alias ClaudetteRelay.Protocol.{Encoding, Keys, Layouts}
  alias ClaudetteRelay.TestDevice

  @origin "https://relay.example.com"
  @account Base.decode16!("0190F5A27C3E7B1A9D2E3F4A5B6C7D8E")

  defp hex(s), do: s |> String.replace(~r/\s+/, "") |> Base.decode16!(case: :lower)
  defp b64!(s), do: s |> Encoding.decode_b64() |> elem(1)
  defp uuid!(s), do: s |> Encoding.uuid_to_bin() |> elem(1)

  setup_all do
    %{a: TestDevice.a(), b: TestDevice.b()}
  end

  describe "keys" do
    test "device A", %{a: a} do
      assert a.ed_pub ==
               hex("03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8")

      assert a.device_id == "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg"

      assert a.x_pub ==
               hex("358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254")

      assert Encoding.b64(TestDevice.binding_sig(a)) ==
               "THSQEDdmJERKvySlZOuUdqY_t7Mas2r2EnAiVX3L6GPdEdYammH2126AB5WhA3fTjCHRRJL_Wa9Qe63vKZcOAw"

      assert Layouts.fingerprint(a.ed_pub) == "80550 84038 13966 57820 24000 48639"
    end

    test "device B", %{b: b} do
      assert b.ed_pub ==
               hex("2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d")

      assert b.device_id == "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0"

      assert b.x_pub ==
               hex("675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f")

      sig =
        b64!(
          "IUuo1fzmaL-VxOIlFaMOQLOR_DHopGbyGdShsOb2NVJOKPfpO_OtPxwmbss5Z9ZkCXbHexhn6IZdrdy9nwupAQ"
        )

      assert TestDevice.binding_sig(b) == sig
      assert Keys.verify(Layouts.x25519_binding(b.ed_pub, b.x_pub), sig, b.ed_pub)
      assert Layouts.fingerprint(b.ed_pub) == "19509 52531 81339 81854 79436 48391"
    end

    test "binding message for A", %{a: a} do
      assert Layouts.x25519_binding(a.ed_pub, a.x_pub) ==
               hex("""
               636c617564657474652d72656c6179007832353531392d62696e64696e6700763100
               03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
               358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
               """)

      assert byte_size(Layouts.prefix("x25519-binding")) == 34
    end

    test "prefix lengths match the label table" do
      for {label, len} <- [
            {"x25519-binding", 34},
            {"fingerprint", 31},
            {"device-record", 33},
            {"socket-auth", 31},
            {"connect-request", 35},
            {"connect-response", 36},
            {"noise-prologue", 34},
            {"direct-upgrade", 34},
            {"team-invite", 31},
            {"iroh-binding", 32},
            {"token-op", 28},
            {"enrol-request", 33}
          ] do
        assert byte_size(Layouts.prefix(label)) == len, label
      end
    end
  end

  describe "device log" do
    test "entry 0: A's self-signed root", %{a: a} do
      record = TestDevice.add_record(a, a, @account, 0, created_at: 1_765_300_000_000)

      assert record ==
               hex("""
               636c617564657474652d72656c6179006465766963652d7265636f72640076310001
               0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
               0000000000000000
               0000000000000000000000000000000000000000000000000000000000000000
               0000019b04145500
               03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
               03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
               358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
               4c749010376624444abf24a564eb9476a63fb7b31ab36af6127022557dcbe863dd11d61a9a61f6d76e800795a10377d38c21d14492ff59af507badef29970e03
               01
               000a53747564696f204d6163
               """)

      assert byte_size(record) == 271

      sig =
        b64!(
          "T5iDBpFsjAJ5nM0Oc3FFhRyVl0L2YOAgJnE-CN7q4WVt2GVDAgicZ8YGr82wpzvLlDbUCW-KvwW--pw7Y5I-Bw"
        )

      assert TestDevice.sign(a, record) == sig
      assert Keys.verify(record, sig, a.ed_pub)

      assert Encoding.b64(Keys.sha256(record <> sig)) ==
               "iGCRtWvTCMqXT75w-7KPjvt76ZNqSNFPw8YaOfKrcME"

      assert {:ok, %{type: :add, seq: 0, name: "Studio Mac", device_kind: 1}} =
               Layouts.parse_device_record(record)
    end

    test "entry 1: A adds B", %{a: a, b: b} do
      prev = b64!("iGCRtWvTCMqXT75w-7KPjvt76ZNqSNFPw8YaOfKrcME")

      record =
        TestDevice.add_record(a, b, @account, 1, prev_hash: prev, created_at: 1_765_300_060_000)

      assert Encoding.b64(record) ==
               "Y2xhdWRldHRlLXJlbGF5AGRldmljZS1yZWNvcmQAdjEAAQGQ9aJ8PnsanS4_SltsfY4AAAAAAAAAAYhgkbVr0wjKl0--cPuyj477e-mTakjRT8PGGjnyq3DBAAABmwQVP2ADoQe_884Qvh1w3RjnS8CZZ-TWMJulDV8d3IZkElUxuCVDuS_xCVURR2rcg2nbbdyTNmWhGXjdoUBO4QZsqVWdZ13VdO13iTELPS52gfN5C0ZsdzsVIf7PNld5WDcepS8hS6jV_OZov5XE4iUVow5As5H8MeikZvIZ1KGw5vY1Uk4o9-k7860_HCZuyzln1mQJdsd7GGfohl2t3L2fC6kBAgAFUGl4ZWw"

      assert byte_size(record) == 266

      sig =
        b64!(
          "l4aLgaMXkg1mcqMW06tQv2N09CiakMleb6L-8i7CrZZhNcrqmXdmuhbmF1ar9ubIvPiVrpFQGCshafH62vP6BQ"
        )

      assert TestDevice.sign(a, record) == sig
      assert Keys.verify(record, sig, a.ed_pub)

      assert Encoding.b64(Keys.sha256(record <> sig)) ==
               "px5MxQeJYVaSG_fmMs3gSI914JyTNfdHGzR4Jq3O3No"
    end

    test "a revoke record is 163 bytes", %{a: a, b: b} do
      assert byte_size(TestDevice.revoke_record(a, b.ed_pub, @account, 2)) == 163
    end
  end

  test "socket auth by B", %{b: b} do
    msg = Layouts.socket_auth(@origin, :binary.copy(<<0xAA>>, 32), @account, b.ed_pub)

    assert msg ==
             hex("""
             636c617564657474652d72656c617900736f636b65742d617574680076310000
             1968747470733a2f2f72656c61792e6578616d706c652e636f6d
             aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
             0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
             2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
             """)

    assert byte_size(msg) == 138

    sig =
      b64!(
        "LQacl20T-8BCyNADvJR_eAinUEocbGYyqfYNo_YKKU9aFJz_txSXMGbK_fe-Fe4BgCHBuHE2J5e2inOL4tu_Ag"
      )

    assert TestDevice.sign(b, msg) == sig
    assert Keys.verify(msg, sig, b.ed_pub)
  end

  test "connect request from B to A", %{a: a, b: b} do
    request =
      b64!(
        "Y2xhdWRldHRlLXJlbGF5AGNvbm5lY3QtcmVxdWVzdAB2MQAAGWh0dHBzOi8vcmVsYXkuZXhhbXBsZS5jb20BkPWjAABwAIAAAAAAAAABAAABmwQWKcABkPWifD57Gp0uP0pbbH2OJUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0DoQe_884Qvh1w3RjnS8CZZ-TWMJulDV8d3IZkElUxuAAAAAAAAAAAAAAAAAAAAAA"
      )

    assert byte_size(request) == 182

    {_id, built, sig} =
      TestDevice.connect_request(b, a, @origin, @account,
        request_id: uuid!("0190f5a3-0000-7000-8000-000000000001"),
        issued_at: 1_765_300_120_000
      )

    assert b64!(built) == request

    assert sig ==
             "5D5ixMS2JO_YnohsABCyeOpiQXD7-CBxU2IVLfCre522a3wp4H2ZhxoJvLMPC8dj0EY27ggdH1oNjpmtVWIUCA"

    assert Keys.verify(request, b64!(sig), b.ed_pub)

    assert {:ok, parsed} = Layouts.parse_connect_request(request)
    assert parsed.origin == @origin
    assert parsed.request_id == uuid!("0190f5a3-0000-7000-8000-000000000001")
    assert parsed.issued_at == 1_765_300_120_000
    assert parsed.guest_account_id == @account
    assert parsed.guest_device_id == b.ed_pub
    assert parsed.host_device_id == a.ed_pub
    assert parsed.resume_session_id == <<0::128>>
  end

  test "connect response from A", %{a: a, b: b} do
    response =
      b64!(
        "Y2xhdWRldHRlLXJlbGF5AGNvbm5lY3QtcmVzcG9uc2UAdjEAABlodHRwczovL3JlbGF5LmV4YW1wbGUuY29tAZD1owAAcACAAAAAAAAAAQAAAZsEFj1IA6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbglQ7kv8QlVEUdq3INp223ckzZloRl43aFATuEGbKlVnQEAAZD1owAAcACAAAAAAAAAAg"
      )

    assert byte_size(response) == 169

    sig =
      b64!(
        "glRdCDRUeqXU6B9ASD1qfU-0LLHBGZJQIiAxlPxEylAk1H3jIX6qOpqqu9_QoGWQ3oAmN_zk4XAluEoxaYGDAQ"
      )

    assert TestDevice.sign(a, response) == sig
    assert Keys.verify(response, sig, a.ed_pub)

    assert {:ok, parsed} = Layouts.parse_connect_response(response)
    assert parsed.decision == :accept
    assert parsed.issued_at == 1_765_300_125_000
    assert parsed.host_device_id == a.ed_pub
    assert parsed.guest_device_id == b.ed_pub
    assert parsed.session_id == uuid!("0190f5a3-0000-7000-8000-000000000002")
  end

  test "noise prologue", %{a: a, b: b} do
    prologue =
      Layouts.noise_prologue(
        uuid!("0190f5a3-0000-7000-8000-000000000003"),
        uuid!("0190f5a3-0000-7000-8000-000000000001"),
        uuid!("0190f5a3-0000-7000-8000-000000000002"),
        b.ed_pub,
        a.ed_pub
      )

    assert prologue ==
             hex("""
             636c617564657474652d72656c6179006e6f6973652d70726f6c6f67756500763100
             0190f5a3000070008000000000000003
             0190f5a3000070008000000000000001
             0190f5a3000070008000000000000002
             2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
             03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
             """)

    assert byte_size(prologue) == 146
  end

  test "token operations", %{a: a, b: b} do
    op1 = Layouts.token_op(1, @origin, :binary.copy(<<0xBB>>, 32), @account, b.ed_pub)

    assert op1 ==
             hex("""
             636c617564657474652d72656c617900746f6b656e2d6f7000763100
             01
             001968747470733a2f2f72656c61792e6578616d706c652e636f6d
             bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
             0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
             2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
             """)

    assert byte_size(op1) == 136

    assert Encoding.b64(TestDevice.sign(b, op1)) ==
             "hDOpABcNISqrXOxPR1_LXEg1-s3okE3dQwkqtBuAkBBk4czmkaFyzHZ6ju0Tz6rbZpTKYlkncJzhBlVt92cYCw"

    op2 = Layouts.token_op(2, @origin, :binary.copy(<<0xBB>>, 32), @account, a.ed_pub)

    sig2 =
      b64!(
        "RAYWBq0T6cVMin0G9HgBBfYZ7H6nbvzzad6uXGf28bOoCr5NeSKi1JKuX7zbn-SKQn8xvqcPmkP6YBbaPhJPDg"
      )

    assert TestDevice.sign(a, op2) == sig2
    assert Keys.verify(op2, sig2, a.ed_pub)
  end

  test "enrolment request by B", %{b: b} do
    ticket_hash = Keys.sha256("K7QM2XPA9DRT")

    assert ticket_hash ==
             hex("8cecfea36189e33632a31f7d2360ead4c568d6ffd8edc33a31d177910dd9512d")

    {request, sig} =
      TestDevice.enrol_request(b, @origin, <<0::128>>, ticket_hash, 1_765_300_030_000)

    assert request ==
             "Y2xhdWRldHRlLXJlbGF5AGVucm9sLXJlcXVlc3QAdjEAABlodHRwczovL3JlbGF5LmV4YW1wbGUuY29tAAABmwQUyjAAAAAAAAAAAAAAAAAAAAAAjOz-o2GJ4zYyox99I2Dq1MVo1v_Y7cM6MdF3kQ3ZUS0lQ7kv8QlVEUdq3INp223ckzZloRl43aFATuEGbKlVnWdd1XTtd4kxCz0udoHzeQtGbHc7FSH-zzZXeVg3HqUv"

    assert byte_size(b64!(request)) == 180

    assert sig ==
             "fVa0UnZhYxvrsIiJ4QDlpUv6vv8up-h8ZhzbOkIvmRq8JP9Pj7VxpcIzL5vzNZCncVx0hA0U3BkZWMsUzV3MAA"

    assert {:ok, parsed} = Layouts.parse_enrol_request(b64!(request))
    assert parsed.ticket_hash == ticket_hash
    assert parsed.device_id == b.ed_pub
    assert parsed.x25519_pub == b.x_pub
  end

  test "direct upgrade proof by B", %{a: a, b: b} do
    proof =
      Layouts.direct_upgrade(
        :binary.copy(<<0x55>>, 32),
        uuid!("0190f5a3-0000-7000-8000-000000000002"),
        b.ed_pub,
        a.ed_pub,
        hex("b00724f2cdfd2ddab21a9963967f35eaf8268c48360a4b656bce4d11a20a5afb")
      )

    assert byte_size(proof) == 178

    assert Encoding.b64(TestDevice.sign(b, proof)) ==
             "mk7owXgCylC84Rjf1KOLrHSyWR8wGB9agEkfyJ5fH6ktoIXG19Ru8pIq0zTZDPp9kHGnmbOtPfgjSWsZfLWoCw"
  end
end
