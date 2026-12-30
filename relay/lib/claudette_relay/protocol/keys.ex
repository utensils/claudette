defmodule ClaudetteRelay.Protocol.Keys do
  @moduledoc """
  Device key checks and signature verification (`relay/PROTOCOL.md` 2.3, 4.1).

  The relay only verifies; it never signs device structures. Every primitive
  comes from OTP `:crypto` (OpenSSL). Nothing here does curve arithmetic.
  """

  # Small-order Ed25519 encodings, compared with the sign bit (top bit of the
  # last byte) cleared. Taken verbatim from libsodium 1.0.18,
  # src/libsodium/crypto_core/ed25519/ref10/ed25519_ref10.c,
  # ge25519_has_small_order/1. Together with the non-canonical encodings of
  # the same points (p-1, p, p+1) this covers every point whose order divides
  # the cofactor 8, which is what `VerifyingKey::is_weak()` rejects.
  @small_order_encodings [
    # 0 (order 4)
    <<0::256>>,
    # 1 (order 1)
    <<1::little-256>>,
    # order 8
    Base.decode16!("26E8958FC2B227B045C3F489F2EF98F0D5DFAC05D3C63339B13802886D53FC05"),
    # order 8
    Base.decode16!("C7176A703D4DD84FBA3C0B760D10670F2A2053FA2C39CCC64EC7FD7792AC037A"),
    # p - 1 (order 2)
    Base.decode16!("ECFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF7F"),
    # p (= 0, order 4)
    Base.decode16!("EDFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF7F"),
    # p + 1 (= 1, order 1)
    Base.decode16!("EEFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF7F")
  ]

  # A fixed non-zero scalar for the X25519 contributory test (4.1).
  @x25519_test_scalar :binary.copy(<<9>>, 32)

  @doc "The small-order Ed25519 encodings (sign bit cleared). For tests."
  def small_order_encodings, do: @small_order_encodings

  @doc """
  Whether a 32-byte Ed25519 public key is weak (small order), ignoring the
  sign bit as libsodium does.
  """
  def weak_ed25519?(<<head::binary-size(31), last>>) do
    Enum.member?(@small_order_encodings, <<head::binary, Bitwise.band(last, 0x7F)>>)
  end

  def weak_ed25519?(_), do: true

  @doc """
  Whether an X25519 public key is non-contributory: X25519 of a fixed scalar
  with it gives all zeros. OpenSSL refuses to derive an all-zero secret and
  raises, which counts as non-contributory too.
  """
  def weak_x25519?(<<_::binary-size(32)>> = pub) do
    :crypto.compute_key(:ecdh, pub, @x25519_test_scalar, :x25519) == <<0::256>>
  rescue
    _ -> true
  end

  def weak_x25519?(_), do: true

  @doc """
  Verifies a pure Ed25519 signature after the weak-key check. Returns a
  boolean and never raises.
  """
  def verify(msg, <<_::binary-size(64)>> = sig, <<_::binary-size(32)>> = pub)
      when is_binary(msg) do
    not weak_ed25519?(pub) and :crypto.verify(:eddsa, :none, msg, sig, [pub, :ed25519])
  rescue
    _ -> false
  end

  def verify(_msg, _sig, _pub), do: false

  @doc "SHA-256."
  def sha256(data), do: :crypto.hash(:sha256, data)

  @doc "`n` bytes from the CSPRNG."
  def random(n), do: :crypto.strong_rand_bytes(n)
end
