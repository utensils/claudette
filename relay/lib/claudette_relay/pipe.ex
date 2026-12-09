defmodule ClaudetteRelay.Pipe do
  @moduledoc """
  The blind pipe: pairs two authenticated binary WebSockets and forwards opaque frames under byte, time and quota caps. It never sees plaintext session content.

  Empty shell: the scaffold only reserves the context. See `relay/PROTOCOL.md`.
  """
end
