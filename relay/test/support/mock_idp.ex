defmodule ClaudetteRelay.MockIdp do
  @moduledoc """
  An OpenID provider for tests, served by Bandit on a loopback port inside
  the test suite: discovery, JWKS and a token endpoint that checks client
  authentication, the redirect URI and the PKCE `S256` verifier.

  The test plays the browser: `authorize/3` takes the relay's redirect URL
  and returns the code the IdP would send back, with the ID-token claims the
  test wants (to break one check at a time).
  """

  @behaviour Plug

  import Plug.Conn

  defstruct [
    :port,
    :issuer,
    :agent,
    :jwk,
    :kid,
    client_id: "relay-client",
    client_secret: "relay-secret"
  ]

  @doc "Starts the provider under the test supervisor."
  def start do
    jwk = JOSE.JWK.generate_key({:rsa, 2048})

    {:ok, agent} =
      ExUnit.Callbacks.start_supervised({Agent, fn -> %{codes: %{}, token_requests: 0} end})

    idp = %__MODULE__{agent: agent, jwk: jwk, kid: "test-key"}

    pid =
      ExUnit.Callbacks.start_supervised!(
        {Bandit,
         plug: {__MODULE__, idp}, scheme: :http, ip: :loopback, port: 0, startup_log: false},
        id: make_ref()
      )

    {:ok, {_ip, port}} = ThousandIsland.listener_info(pid)
    issuer = "http://127.0.0.1:#{port}"
    Agent.update(agent, &Map.put(&1, :issuer, issuer))
    %{idp | port: port, issuer: issuer}
  end

  @doc "The relay's `:oidc` config for this provider."
  def relay_config(idp, display_name \\ "Test SSO") do
    %{
      issuer: idp.issuer,
      client_id: idp.client_id,
      client_secret: idp.client_secret,
      display_name: display_name,
      allow_insecure_http: true
    }
  end

  @doc """
  The browser visit to the authorization endpoint: checks what the relay put
  in `redirect_url`, then returns the callback query (`code` and `state`).
  `claims` are merged into the ID token; a key mapped to `:delete` is
  removed. Options: `sign_with` (another JWK), `alg`.
  """
  def authorize(idp, redirect_url, claims \\ %{}, opts \\ []) do
    %URI{query: query} = URI.parse(redirect_url)
    params = URI.decode_query(query)
    code = Base.url_encode64(:crypto.strong_rand_bytes(16), padding: false)
    now = System.system_time(:second)

    base = %{
      "iss" => idp.issuer,
      "sub" => "user-1",
      "aud" => idp.client_id,
      "exp" => now + 300,
      "iat" => now,
      "nonce" => params["nonce"],
      "name" => "Ada Lovelace"
    }

    claims =
      Enum.reduce(claims, base, fn
        {k, :delete}, acc -> Map.delete(acc, k)
        {k, v}, acc -> Map.put(acc, k, v)
      end)

    entry = %{
      challenge: params["code_challenge"],
      method: params["code_challenge_method"],
      redirect_uri: params["redirect_uri"],
      claims: claims,
      opts: opts
    }

    Agent.update(idp.agent, &put_in(&1, [:codes, code], entry))
    %{params: params, callback: %{"code" => code, "state" => params["state"]}}
  end

  @doc "How many token requests reached the provider."
  def token_requests(idp), do: Agent.get(idp.agent, & &1.token_requests)

  @impl true
  def init(idp), do: idp

  # The listener starts before its port, and so the issuer, is known.
  @impl true
  def call(conn, %{issuer: nil} = idp),
    do: route(conn, %{idp | issuer: Agent.get(idp.agent, & &1.issuer)})

  defp route(%{method: "GET", request_path: "/.well-known/openid-configuration"} = conn, idp) do
    json(conn, 200, %{
      "issuer" => idp.issuer,
      "authorization_endpoint" => idp.issuer <> "/authorize",
      "token_endpoint" => idp.issuer <> "/token",
      "jwks_uri" => idp.issuer <> "/jwks",
      "response_types_supported" => ["code"],
      "subject_types_supported" => ["public"],
      "id_token_signing_alg_values_supported" => ["RS256"],
      "token_endpoint_auth_methods_supported" => ["client_secret_basic"],
      "code_challenge_methods_supported" => ["S256"],
      "scopes_supported" => ["openid", "profile", "email"]
    })
  end

  defp route(%{method: "GET", request_path: "/jwks"} = conn, idp) do
    {_, public} = JOSE.JWK.to_public_map(idp.jwk)

    json(conn, 200, %{
      "keys" => [Map.merge(public, %{"kid" => idp.kid, "use" => "sig", "alg" => "RS256"})]
    })
  end

  defp route(%{method: "POST", request_path: "/token"} = conn, idp) do
    Agent.update(idp.agent, &Map.update!(&1, :token_requests, fn n -> n + 1 end))
    {:ok, body, conn} = read_body(conn)
    params = URI.decode_query(body)
    entry = Agent.get_and_update(idp.agent, &pop_in(&1, [:codes, params["code"]]))

    cond do
      not client_authenticated?(conn, idp) ->
        json(conn, 401, %{"error" => "invalid_client"})

      is_nil(entry) or params["grant_type"] != "authorization_code" ->
        json(conn, 400, %{"error" => "invalid_grant"})

      params["redirect_uri"] != entry.redirect_uri ->
        json(conn, 400, %{"error" => "invalid_grant", "error_description" => "redirect_uri"})

      entry.method != "S256" or not is_binary(params["code_verifier"]) or
          Base.url_encode64(:crypto.hash(:sha256, params["code_verifier"]), padding: false) !=
            entry.challenge ->
        json(conn, 400, %{"error" => "invalid_grant", "error_description" => "pkce"})

      true ->
        json(conn, 200, %{
          "access_token" => "idp-access-token",
          "token_type" => "Bearer",
          "expires_in" => 300,
          "id_token" => sign(idp, entry.claims, entry.opts)
        })
    end
  end

  defp route(conn, _idp), do: send_resp(conn, 404, "")

  defp client_authenticated?(conn, idp) do
    expected = "Basic " <> Base.encode64(form(idp.client_id) <> ":" <> form(idp.client_secret))
    get_req_header(conn, "authorization") == [expected]
  end

  # RFC 6749 2.3.1: client credentials are form-encoded before Basic.
  defp form(value), do: URI.encode_www_form(value)

  defp sign(idp, claims, opts) do
    jwk = Keyword.get(opts, :sign_with, idp.jwk)
    alg = Keyword.get(opts, :alg, "RS256")

    {_, token} =
      JOSE.JWT.sign(jwk, %{"alg" => alg, "kid" => idp.kid}, claims) |> JOSE.JWS.compact()

    token
  end

  defp json(conn, status, body) do
    conn
    |> put_resp_content_type("application/json")
    |> send_resp(status, Jason.encode!(body))
  end
end
