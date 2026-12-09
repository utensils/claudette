defmodule ClaudetteRelay.Protocol.Layouts do
  @moduledoc """
  The canonical binary layouts of `relay/PROTOCOL.md` section 2.2: builders
  for the structures the relay checks a signature over, and exact parsers for
  the structures clients send. JSON is never signed.

  Parsers reject a wrong prefix, an unknown enum value, a bad length and any
  trailing byte.
  """

  alias ClaudetteRelay.Protocol.Keys

  @doc ~S"""
  `"claudette-relay" 0x00 label 0x00 "v1" 0x00`.
  """
  def prefix(label), do: "claudette-relay" <> <<0>> <> label <> <<0>> <> "v1" <> <<0>>

  @doc "A `str16`: u16 byte length, then the bytes."
  def str16(value) when byte_size(value) <= 0xFFFF,
    do: <<byte_size(value)::unsigned-big-16, value::binary>>

  ## Builders (structures the relay verifies a signature over, and test vectors)

  @doc "4.2: the 98-byte message the Ed25519 key signs to bind the X25519 key."
  def x25519_binding(<<_::binary-size(32)>> = ed_pub, <<_::binary-size(32)>> = x_pub),
    do: prefix("x25519-binding") <> ed_pub <> x_pub

  @doc "4.3: the human fingerprint of an Ed25519 public key."
  def fingerprint(<<_::binary-size(32)>> = ed_pub) do
    h = Keys.sha256(prefix("fingerprint") <> ed_pub)

    for i <- 0..5 do
      <<group::unsigned-big-40>> = binary_part(h, 5 * i, 5)
      group |> rem(100_000) |> Integer.to_string() |> String.pad_leading(5, "0")
    end
    |> Enum.join(" ")
  end

  @doc "7.2: the control-socket authentication message."
  def socket_auth(
        origin,
        <<_::binary-size(32)>> = nonce,
        <<_::binary-size(16)>> = account_id,
        <<_::binary-size(32)>> = device_id
      ),
      do: prefix("socket-auth") <> str16(origin) <> nonce <> account_id <> device_id

  @doc "5.4: a device-signed token operation (`op` 1 = issue, 2 = revoke all)."
  def token_op(
        op,
        origin,
        <<_::binary-size(32)>> = nonce,
        <<_::binary-size(16)>> = account_id,
        <<_::binary-size(32)>> = device_id
      )
      when op in [1, 2],
      do: prefix("token-op") <> <<op>> <> str16(origin) <> nonce <> account_id <> device_id

  @doc "10.2: the Noise prologue. The relay does not use it; it is here for the vectors."
  def noise_prologue(pipe_id, request_id, session_id, guest_device_id, host_device_id),
    do:
      prefix("noise-prologue") <>
        pipe_id <> request_id <> session_id <> guest_device_id <> host_device_id

  @doc "11.2: the direct upgrade proof. The relay does not use it; it is here for the vectors."
  def direct_upgrade(token, session_id, guest_device_id, host_device_id, cert_fingerprint),
    do:
      prefix("direct-upgrade") <>
        token <> session_id <> guest_device_id <> host_device_id <> cert_fingerprint

  ## Parsers

  @record_prefix "claudette-relay\0device-record\0v1\0"
  @enrol_prefix "claudette-relay\0enrol-request\0v1\0"
  @connect_request_prefix "claudette-relay\0connect-request\0v1\0"
  @connect_response_prefix "claudette-relay\0connect-response\0v1\0"

  @device_kinds %{1 => :desktop, 2 => :mobile, 3 => :server}
  @revoke_reasons %{1 => :retired, 2 => :lost, 3 => :compromised}

  @doc "The wire name of a device kind byte."
  def device_kind_name(kind) when is_map_key(@device_kinds, kind),
    do: Atom.to_string(@device_kinds[kind])

  @doc "The device kind byte for a wire name (`desktop`, `mobile`, `server`)."
  def device_kind_byte(name) do
    Enum.find_value(@device_kinds, :error, fn {byte, atom} ->
      if Atom.to_string(atom) == name, do: {:ok, byte}
    end)
  end

  @doc """
  6.2: parses a device log record. Returns `{:ok, map}` or `:error`.
  """
  def parse_device_record(
        <<@record_prefix, type, account_id::binary-size(16), seq::unsigned-big-64,
          prev_hash::binary-size(32), created_at::unsigned-big-64, signer::binary-size(32),
          subject::binary-size(32), body::binary>>
      ) do
    header = %{
      account_id: account_id,
      seq: seq,
      prev_hash: prev_hash,
      created_at: created_at,
      signer: signer,
      subject: subject
    }

    case {type, body} do
      {1,
       <<x_pub::binary-size(32), binding_sig::binary-size(64), kind, len::unsigned-big-16,
         name::binary-size(len)>>}
      when is_map_key(@device_kinds, kind) and len in 1..64 ->
        if String.valid?(name) do
          {:ok,
           Map.merge(header, %{
             type: :add,
             x25519_pub: x_pub,
             binding_sig: binding_sig,
             device_kind: kind,
             name: name
           })}
        else
          :error
        end

      {2, <<reason>>} when is_map_key(@revoke_reasons, reason) ->
        {:ok, Map.merge(header, %{type: :revoke, reason: reason})}

      _ ->
        :error
    end
  end

  def parse_device_record(_), do: :error

  @doc "6.4: parses a new device's enrolment request."
  def parse_enrol_request(
        <<@enrol_prefix, len::unsigned-big-16, origin::binary-size(len),
          issued_at::unsigned-big-64, account_id::binary-size(16), ticket_hash::binary-size(32),
          device_id::binary-size(32), x_pub::binary-size(32)>>
      ) do
    {:ok,
     %{
       origin: origin,
       issued_at: issued_at,
       account_id: account_id,
       ticket_hash: ticket_hash,
       device_id: device_id,
       x25519_pub: x_pub
     }}
  end

  def parse_enrol_request(_), do: :error

  @doc "8.2: parses a guest's connect request."
  def parse_connect_request(
        <<@connect_request_prefix, len::unsigned-big-16, origin::binary-size(len),
          request_id::binary-size(16), issued_at::unsigned-big-64,
          guest_account_id::binary-size(16), guest_device_id::binary-size(32),
          host_device_id::binary-size(32), resume_session_id::binary-size(16)>>
      ) do
    {:ok,
     %{
       origin: origin,
       request_id: request_id,
       issued_at: issued_at,
       guest_account_id: guest_account_id,
       guest_device_id: guest_device_id,
       host_device_id: host_device_id,
       resume_session_id: resume_session_id
     }}
  end

  def parse_connect_request(_), do: :error

  @doc "8.3: parses a host's connect response."
  def parse_connect_response(
        <<@connect_response_prefix, len::unsigned-big-16, origin::binary-size(len),
          request_id::binary-size(16), issued_at::unsigned-big-64,
          host_device_id::binary-size(32), guest_device_id::binary-size(32), decision,
          deny_reason, session_id::binary-size(16)>>
      )
      when (decision == 1 and deny_reason == 0) or (decision == 2 and deny_reason in 1..4) do
    {:ok,
     %{
       origin: origin,
       request_id: request_id,
       issued_at: issued_at,
       host_device_id: host_device_id,
       guest_device_id: guest_device_id,
       decision: if(decision == 1, do: :accept, else: :deny),
       deny_reason: deny_reason,
       session_id: session_id
     }}
  end

  def parse_connect_response(_), do: :error

  @team_invite_prefix "claudette-relay\0team-invite\0v1\0"

  @doc "12.3: builds a team invite record. The relay does not sign it; tests and vectors do."
  def team_invite(
        origin,
        <<_::binary-size(16)>> = invite_id,
        <<_::binary-size(16)>> = team_id,
        <<_::binary-size(16)>> = inviter_account_id,
        <<_::binary-size(32)>> = inviter_device_id,
        <<_::binary-size(16)>> = target_account_id,
        <<_::binary-size(32)>> = secret_hash,
        expires_at
      ),
      do:
        prefix("team-invite") <>
          str16(origin) <>
          invite_id <>
          team_id <>
          inviter_account_id <>
          inviter_device_id <>
          target_account_id <> secret_hash <> <<expires_at::unsigned-big-64>>

  @doc """
  12.3: parses a team invite record. `target_account_id` is nil for a link
  invite (16 zero bytes) and `secret_hash` nil for a targeted one (32 zero
  bytes). Exactly one of them must be set.
  """
  def parse_team_invite(
        <<@team_invite_prefix, len::unsigned-big-16, origin::binary-size(len),
          invite_id::binary-size(16), team_id::binary-size(16),
          inviter_account_id::binary-size(16), inviter_device_id::binary-size(32),
          target::binary-size(16), secret_hash::binary-size(32), expires_at::unsigned-big-64>>
      ) do
    target = if target == <<0::128>>, do: nil, else: target
    secret_hash = if secret_hash == <<0::256>>, do: nil, else: secret_hash

    if is_nil(target) != is_nil(secret_hash) do
      {:ok,
       %{
         origin: origin,
         invite_id: invite_id,
         team_id: team_id,
         inviter_account_id: inviter_account_id,
         inviter_device_id: inviter_device_id,
         target_account_id: target,
         secret_hash: secret_hash,
         expires_at: expires_at
       }}
    else
      :error
    end
  end

  def parse_team_invite(_), do: :error
end
