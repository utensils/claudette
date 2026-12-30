defmodule ClaudetteRelay.TestDevice do
  @moduledoc """
  Test-only device identities and signing. The relay itself never signs a
  device structure; tests play the client's part with these helpers.

  `a/0` and `b/0` are the keys of `relay/PROTOCOL.md` section 19.
  """

  alias ClaudetteRelay.Protocol.{Encoding, Layouts}

  defstruct [:ed_pub, :ed_priv, :x_pub, :x_priv, :device_id, :name, :kind]

  @doc "Device A of the test vectors (seed 0x00..0x1f, X25519 secret 0x20..0x3f)."
  def a, do: from_seeds(seq(0x00), seq(0x20), "Studio Mac", 1)

  @doc "Device B of the test vectors (seed 0x40..0x5f, X25519 secret 0x60..0x7f)."
  def b, do: from_seeds(seq(0x40), seq(0x60), "Pixel", 2)

  @doc "Device C of the phase 3 vectors (seed 0x80..0x9f, X25519 secret 0xa0..0xbf), a desktop."
  def c, do: from_seeds(seq(0x80), seq(0xA0), "Device C", 1)

  @doc "A fresh random device."
  def new(name \\ "Device", kind \\ 1),
    do: from_seeds(:crypto.strong_rand_bytes(32), :crypto.strong_rand_bytes(32), name, kind)

  defp seq(start), do: :binary.list_to_bin(Enum.to_list(start..(start + 31)))

  defp from_seeds(ed_seed, x_secret, name, kind) do
    {ed_pub, ed_priv} = :crypto.generate_key(:eddsa, :ed25519, ed_seed)
    {x_pub, x_priv} = :crypto.generate_key(:ecdh, :x25519, x_secret)

    %__MODULE__{
      ed_pub: ed_pub,
      ed_priv: ed_priv,
      x_pub: x_pub,
      x_priv: x_priv,
      device_id: Encoding.b64(ed_pub),
      name: name,
      kind: kind
    }
  end

  @doc "Signs `msg` with the device's Ed25519 key."
  def sign(%__MODULE__{ed_priv: priv}, msg),
    do: :crypto.sign(:eddsa, :none, msg, [priv, :ed25519])

  @doc "The 4.2 binding signature."
  def binding_sig(dev), do: sign(dev, Layouts.x25519_binding(dev.ed_pub, dev.x_pub))

  @doc "The `device` JSON object used in enrolment requests."
  def device_json(dev) do
    %{
      "device_id" => dev.device_id,
      "x25519_pub" => Encoding.b64(dev.x_pub),
      "binding_sig" => Encoding.b64(binding_sig(dev)),
      "device_kind" => Layouts.device_kind_name(dev.kind),
      "name" => dev.name
    }
  end

  @doc """
  Builds a device log record (6.2). `opts`: `:prev_hash` (default zeros),
  `:created_at`, `:reason` for revokes.
  """
  def add_record(signer, subject, account_bin, seq, opts \\ []) do
    header(1, account_bin, seq, signer, subject, opts) <>
      subject.x_pub <>
      Keyword.get(opts, :binding_sig, binding_sig(subject)) <>
      <<subject.kind>> <> Layouts.str16(subject.name)
  end

  def revoke_record(signer, subject_pub, account_bin, seq, opts \\ []) do
    header(2, account_bin, seq, signer, %{ed_pub: subject_pub}, opts) <>
      <<Keyword.get(opts, :reason, 1)>>
  end

  defp header(type, account_bin, seq, signer, subject, opts) do
    Layouts.prefix("device-record") <>
      <<type>> <>
      account_bin <>
      <<seq::unsigned-big-64>> <>
      Keyword.get(opts, :prev_hash, <<0::256>>) <>
      <<Keyword.get(opts, :created_at, System.system_time(:millisecond))::unsigned-big-64>> <>
      signer.ed_pub <> subject.ed_pub
  end

  @doc "A signed wire entry and its entry_hash."
  def entry(signer, record) do
    sig = sign(signer, record)
    seq = record |> Layouts.parse_device_record() |> elem(1) |> Map.fetch!(:seq)

    {%{"seq" => seq, "record" => Encoding.b64(record), "signature" => Encoding.b64(sig)},
     :crypto.hash(:sha256, record <> sig)}
  end

  @doc "An enrolment request (6.4) signed by `dev`."
  def enrol_request(dev, origin, account_bin, ticket_hash, issued_at \\ nil) do
    issued_at = issued_at || System.system_time(:millisecond)

    request =
      Layouts.prefix("enrol-request") <>
        Layouts.str16(origin) <>
        <<issued_at::unsigned-big-64>> <> account_bin <> ticket_hash <> dev.ed_pub <> dev.x_pub

    {Encoding.b64(request), Encoding.b64(sign(dev, request))}
  end

  @doc "A connect request (8.2) from `guest` to `host`, signed by `guest`."
  def connect_request(guest, host, origin, account_bin, opts \\ []) do
    request_id = Keyword.get(opts, :request_id, Ecto.UUID.bingenerate())

    request =
      Layouts.prefix("connect-request") <>
        Layouts.str16(origin) <>
        request_id <>
        <<Keyword.get(opts, :issued_at, System.system_time(:millisecond))::unsigned-big-64>> <>
        account_bin <> guest.ed_pub <> host.ed_pub <> Keyword.get(opts, :resume, <<0::128>>)

    {request_id, Encoding.b64(request),
     Encoding.b64(sign(Keyword.get(opts, :signer, guest), request))}
  end

  @doc "A connect response (8.3) from `host`, signed by `host`."
  def connect_response(host, guest, origin, request_id, opts \\ []) do
    {decision, reason, session} =
      case Keyword.get(opts, :decision, :accept) do
        :accept -> {1, 0, Keyword.get(opts, :session_id, Ecto.UUID.bingenerate())}
        :deny -> {2, Keyword.get(opts, :deny_reason, 1), <<0::128>>}
      end

    response =
      Layouts.prefix("connect-response") <>
        Layouts.str16(origin) <>
        request_id <>
        <<System.system_time(:millisecond)::unsigned-big-64>> <>
        host.ed_pub <> guest.ed_pub <> <<decision, reason>> <> session

    {Encoding.b64(response), Encoding.b64(sign(Keyword.get(opts, :signer, host), response))}
  end

  @doc """
  A team invite record (12.3) signed by `inviter` (or `opts[:signer]`).
  `opts`: `:invite_id` (16 bytes), `:target` (16-byte account id, nil for a
  link invite), `:secret` (32 bytes, link invites), `:expires_at` (ms),
  `:origin`. Returns `{invite_id, secret, record_b64, signature_b64}`.
  """
  def team_invite(inviter, team_bin, inviter_account_bin, opts \\ []) do
    invite_id = Keyword.get(opts, :invite_id, Ecto.UUID.bingenerate())
    target = Keyword.get(opts, :target)
    secret = if target, do: nil, else: Keyword.get(opts, :secret, :crypto.strong_rand_bytes(32))
    secret_hash = if secret, do: :crypto.hash(:sha256, secret), else: <<0::256>>

    record =
      Layouts.team_invite(
        Keyword.get(opts, :origin, "https://relay.example.com"),
        invite_id,
        team_bin,
        inviter_account_bin,
        Keyword.get(opts, :inviter_device, inviter.ed_pub),
        target || <<0::128>>,
        secret_hash,
        Keyword.get(opts, :expires_at, System.system_time(:millisecond) + 86_400_000)
      )

    {invite_id, secret, Encoding.b64(record),
     Encoding.b64(sign(Keyword.get(opts, :signer, inviter), record))}
  end
end
