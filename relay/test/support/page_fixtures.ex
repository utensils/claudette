defmodule ClaudetteRelay.PageFixtures do
  @moduledoc "Plays the publishing client of PROTOCOL.md 22: builds and signs page operations."

  import Plug.Conn
  import Phoenix.ConnTest

  alias ClaudetteRelay.Config
  alias ClaudetteRelay.Protocol.{Encoding, Keys, PageOp}
  alias ClaudetteRelay.TestDevice

  @endpoint ClaudetteRelayWeb.Endpoint
  @day_ms 86_400_000

  @doc "A fresh random page id (16 bytes)."
  def page_id, do: :crypto.strong_rand_bytes(16)

  @doc "A private-link blob (22.4) of `html` under `key` for `page_id`."
  def seal(html, key, page_id, nonce \\ :crypto.strong_rand_bytes(12)) do
    aad = PageOp.link_aad(1, page_id)
    {ct, tag} = :crypto.crypto_one_time_aead(:aes_256_gcm, key, nonce, html, aad, 16, true)
    <<1>> <> nonce <> ct <> tag
  end

  @doc """
  A signed upload. `opts`: `:op` (`:publish`), `:mode` (`:public`),
  `:revision` (1), `:issued_at` (now), `:expires_at` (7 days later),
  `:origin`, `:account_bin`, `:signer` (defaults to `dev`), and the content
  fields, which default to the content's real size and hash.
  """
  def upload(ctx, dev, page_id, content, opts \\ []) do
    op = Keyword.get(opts, :op, :publish)
    now = System.system_time(:millisecond)
    issued_at = Keyword.get(opts, :issued_at, now)
    unpublish? = op == :unpublish

    fields = %{
      op: op,
      relay_origin: Keyword.get(opts, :origin, Config.origin()),
      page_id: page_id,
      mode: Keyword.get(opts, :mode, :public),
      account_id: Keyword.get(opts, :account_bin, ctx.account_bin),
      device_id: dev.ed_pub,
      issued_at: issued_at,
      revision: Keyword.get(opts, :revision, 1),
      expires_at:
        Keyword.get(opts, :expires_at, if(unpublish?, do: 0, else: issued_at + 7 * @day_ms)),
      content_size: Keyword.get(opts, :content_size, byte_size(content)),
      content_hash:
        Keyword.get(
          opts,
          :content_hash,
          if(unpublish?, do: <<0::256>>, else: Keys.sha256(content))
        )
    }

    page_op = PageOp.build(fields)
    sig = TestDevice.sign(Keyword.get(opts, :signer, dev), page_op)
    PageOp.frame(page_op, sig, content)
  end

  @doc "POSTs an upload to /api/v1/pages."
  def post_upload(body, access_token, content_type \\ "application/vnd.claudette.page-op") do
    build_conn()
    |> put_req_header("content-type", content_type)
    |> put_req_header("authorization", "Bearer " <> access_token)
    |> post("/api/v1/pages", body)
  end

  @doc "Publishes a page and returns the response body."
  def publish!(ctx, dev, page_id, content, opts \\ []) do
    ctx
    |> upload(dev, page_id, content, opts)
    |> post_upload(Keyword.get(opts, :access_token, ctx.tokens.access_token))
    |> json_response(200)
  end

  @doc "A request to the content host."
  def content(method, path, headers \\ [], body \\ nil, host \\ nil) do
    host = host || ClaudetteRelay.Pages.ContentHost.host() || "pages.example.net"
    conn = %{build_conn() | host: host}
    conn = Enum.reduce(headers, conn, fn {k, v}, c -> put_req_header(c, k, v) end)
    dispatch(conn, ClaudetteRelayWeb.ContentEndpoint, method, path, body)
  end

  @doc "The content-host path of a page."
  def path(:public, page_id), do: "/p/" <> Encoding.b64(page_id)
  def path(:private_link, page_id), do: "/l/" <> Encoding.b64(page_id)
end
