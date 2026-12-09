defmodule ClaudetteRelay.Oidc do
  @moduledoc """
  OIDC sign-in (PROTOCOL.md 5.3). The relay is a confidential relying party
  using the authorization code flow with PKCE `S256` and a `nonce`, through
  `oidcc` (OpenID-certified, Erlang Ecosystem Foundation). The app never sees
  OIDC tokens: it opens `browser_url` and polls with a secret.

  Login states: `pending` (created) -> `opened` (first browser load) ->
  `awaiting_approval` (callback validated) -> `complete` or `denied`.
  Every transition is a conditional `UPDATE`, so each happens at most once.
  """

  import Ecto.Query

  alias ClaudetteRelay.{Accounts, Config, Repo, Tokens}
  alias ClaudetteRelay.Protocol.{Encoding, Keys}
  alias ClaudetteRelay.Schemas.{Account, LoginRequest}

  @provider ClaudetteRelay.Oidc.Provider

  @doc "Whether OIDC is configured (issuer, client id and secret)."
  def configured?, do: is_map(Config.oidc())

  @doc "Child specs for the supervision tree: the provider worker when configured."
  def child_specs do
    case Config.oidc() do
      %{issuer: issuer} = config -> [worker_spec(issuer, config)]
      _ -> []
    end
  end

  @doc "The oidcc provider-configuration worker for `issuer`."
  def worker_spec(issuer, config) do
    quirks = if config[:allow_insecure_http], do: %{allow_unsafe_http: true}, else: %{}

    {Oidcc.ProviderConfiguration.Worker,
     %{
       issuer: issuer,
       name: @provider,
       provider_configuration_opts: %{quirks: quirks},
       backoff_type: :random_exponential
     }}
  end

  @doc "Step 1: starts a login for `device_name`."
  def start(device_name) do
    if Accounts.valid_display_name?(device_name) do
      now = DateTime.utc_now()
      id = Encoding.new_id()
      poll_secret = Keys.random(32)
      <<n::unsigned-32>> = Keys.random(4)
      digits = n |> rem(1_000_000) |> Integer.to_string() |> String.pad_leading(6, "0")
      user_code = String.slice(digits, 0, 3) <> "-" <> String.slice(digits, 3, 3)
      ttl = Config.timeout(:login_ttl_s)

      Repo.insert!(%LoginRequest{
        id: id,
        poll_secret_hash: Keys.sha256(poll_secret),
        device_name: device_name,
        user_code: user_code,
        status: "pending",
        expires_at: DateTime.add(now, ttl, :second),
        inserted_at: now,
        updated_at: now
      })

      {:ok,
       %{
         login_id: id,
         poll_secret: Encoding.b64(poll_secret),
         browser_url: Config.origin() <> "/login/oidc/" <> id,
         user_code: user_code,
         expires_in: ttl,
         interval: Config.timeout(:login_interval_s)
       }}
    else
      {:error, :invalid_request}
    end
  end

  @doc """
  Step 2: the first browser load binds the login and returns the redirect to
  the issuer and the `state` to set as a cookie. Any later load is `:gone`.
  """
  def open(login_id) do
    state = Encoding.b64(Keys.random(32))
    nonce = Encoding.b64(Keys.random(32))
    verifier = Encoding.b64(Keys.random(32))
    now = DateTime.utc_now()

    with {:ok, _} <- Ecto.UUID.cast(login_id) |> ok_or(:gone),
         {1, [login]} <-
           Repo.update_all(
             from(l in LoginRequest,
               where: l.id == ^login_id and l.status == "pending" and l.expires_at > ^now,
               select: l
             ),
             set: [
               status: "opened",
               state_hash: Keys.sha256(state),
               oidc_nonce: nonce,
               code_verifier: verifier,
               updated_at: now
             ]
           ),
         config = Config.oidc(),
         {:ok, url} <-
           Oidcc.create_redirect_url(@provider, config.client_id, config.client_secret, %{
             redirect_uri: redirect_uri(),
             scopes: ["openid", "profile", "email"],
             state: state,
             nonce: nonce,
             pkce_verifier: verifier,
             require_pkce: true
           }) do
      _ = login
      {:ok, IO.iodata_to_binary(url), state}
    else
      {:error, _} -> {:error, :gone}
      _ -> {:error, :gone}
    end
  end

  @doc "The callback URL registered with the IdP."
  def redirect_uri, do: Config.origin() <> "/login/oidc/callback"

  @doc """
  Step 3: validates `state` against the cookie and the stored hash, marks the
  login used whatever the outcome, exchanges the code and validates the ID
  token. Returns `{:ok, login, csrf_token}` for the confirmation page, or
  `{:error, reason}`.
  """
  def callback(params, cookie_state) do
    state = params["state"]

    with true <- (is_binary(state) and is_binary(cookie_state)) || {:error, :bad_state},
         true <- Plug.Crypto.secure_compare(state, cookie_state) || {:error, :bad_state},
         {:ok, login} <- use_login(Keys.sha256(state)) do
      case params do
        %{"code" => code} when is_binary(code) ->
          with {:ok, claims} <- exchange(code, login) do
            await_approval(login, claims)
          else
            {:error, reason} -> deny(login, reason)
          end

        _ ->
          # The IdP returned an error (for example access_denied).
          deny(login, :idp_error)
      end
    end
  end

  # The login becomes used whatever the outcome (5.3 step 3.1).
  defp use_login(state_hash) do
    now = DateTime.utc_now()

    query =
      from l in LoginRequest,
        where: l.state_hash == ^state_hash and l.status == "opened" and l.expires_at > ^now,
        select: l

    case Repo.update_all(query, set: [status: "callback", updated_at: now]) do
      {1, [login]} -> {:ok, login}
      _ -> {:error, :bad_state}
    end
  end

  defp exchange(code, login) do
    config = Config.oidc()

    opts = %{
      redirect_uri: redirect_uri(),
      pkce_verifier: login.code_verifier,
      require_pkce: true,
      nonce: login.oidc_nonce
    }

    case Oidcc.retrieve_token(code, @provider, config.client_id, config.client_secret, opts) do
      {:ok, %Oidcc.Token{id: %Oidcc.Token.Id{claims: claims}}} -> check_claims(claims, config)
      {:ok, _} -> {:error, :no_id_token}
      {:error, _} -> {:error, :token_rejected}
    end
  end

  # oidcc checks the signature against the JWKS, aud, azp, exp and nonce. The
  # relay adds the two checks of 5.3 step 3.3 it does not make itself.
  defp check_claims(claims, config) do
    now = System.system_time(:second)
    window = Config.timeout(:oidc_iat_window_s)

    cond do
      claims["iss"] != config.issuer -> {:error, :iss}
      not is_integer(claims["iat"]) or abs(now - claims["iat"]) > window -> {:error, :iat}
      # oidcc matched the nonce when present; a missing one must not pass.
      not is_binary(claims["nonce"]) -> {:error, :nonce}
      not is_binary(claims["sub"]) -> {:error, :sub}
      true -> {:ok, claims}
    end
  end

  defp await_approval(login, claims) do
    csrf = Encoding.b64(Keys.random(32))
    now = DateTime.utc_now()

    name =
      [claims["name"], claims["preferred_username"], claims["email"]]
      |> Enum.find(&(is_binary(&1) and &1 != ""))
      |> Kernel.||("Claudette user")
      |> truncate_utf8(64)

    {1, [login]} =
      Repo.update_all(
        from(l in LoginRequest, where: l.id == ^login.id and l.status == "callback", select: l),
        set: [
          status: "awaiting_approval",
          csrf_hash: Keys.sha256(csrf),
          oidc_iss: claims["iss"],
          oidc_sub: claims["sub"],
          oidc_name: name,
          oidc_nonce: nil,
          code_verifier: nil,
          updated_at: now
        ]
      )

    {:ok, login, csrf}
  end

  defp deny(login, reason) do
    Repo.update_all(from(l in LoginRequest, where: l.id == ^login.id),
      set: [status: "denied", oidc_nonce: nil, code_verifier: nil, updated_at: DateTime.utc_now()]
    )

    {:error, reason}
  end

  @doc """
  Step 3.4 and 3.5: the user pressed Approve (`:approve`) or Cancel
  (`:cancel`) on the confirmation page. Requires the CSRF token from the page
  and the state cookie of the browser that started the login.
  """
  def decide(login_id, decision, csrf, cookie_state) when decision in [:approve, :cancel] do
    now = DateTime.utc_now()

    with {:ok, _} <- Ecto.UUID.cast(login_id) |> ok_or(:gone),
         %LoginRequest{status: "awaiting_approval"} = login <-
           Repo.get(LoginRequest, login_id) || {:error, :gone},
         true <- DateTime.compare(login.expires_at, now) == :gt || {:error, :gone},
         true <-
           (is_binary(csrf) and Plug.Crypto.secure_compare(Keys.sha256(csrf), login.csrf_hash)) ||
             {:error, :csrf},
         true <-
           (is_binary(cookie_state) and
              Plug.Crypto.secure_compare(Keys.sha256(cookie_state), login.state_hash)) ||
             {:error, :csrf} do
      if decision == :approve, do: complete(login), else: deny_open(login)
    end
  end

  defp complete(login) do
    Repo.transaction(fn ->
      {account, created?} = find_or_create(login)

      case Repo.update_all(
             from(l in LoginRequest,
               where: l.id == ^login.id and l.status == "awaiting_approval"
             ),
             set: [
               status: "complete",
               account_id: account.id,
               account_created: created?,
               updated_at: DateTime.utc_now()
             ]
           ) do
        {1, _} -> :complete
        _ -> Repo.rollback(:gone)
      end
    end)
  end

  defp deny_open(login) do
    case Repo.update_all(
           from(l in LoginRequest, where: l.id == ^login.id and l.status == "awaiting_approval"),
           set: [status: "denied", updated_at: DateTime.utc_now()]
         ) do
      {1, _} -> {:ok, :denied}
      _ -> {:error, :gone}
    end
  end

  defp find_or_create(login) do
    case Repo.get_by(Account, oidc_iss: login.oidc_iss, oidc_sub: login.oidc_sub) do
      %Account{} = account ->
        {account, false}

      nil ->
        account =
          Accounts.insert_account(login.oidc_name, %{iss: login.oidc_iss, sub: login.oidc_sub})

        {account, true}
    end
  end

  @doc "Step 4: the app's poll. `complete` and its tokens are returned exactly once."
  def poll(login_id, poll_secret) do
    now = DateTime.utc_now()

    with {:ok, _} <- Ecto.UUID.cast(login_id) |> ok_or(:login_expired),
         {:ok, secret} <- Encoding.decode_b64(poll_secret, 32) |> ok_or(:login_expired),
         %LoginRequest{} = login <- Repo.get(LoginRequest, login_id) || {:error, :login_expired},
         true <-
           Plug.Crypto.secure_compare(login.poll_secret_hash, Keys.sha256(secret)) ||
             {:error, :login_expired},
         :ok <- pace(login, now) do
      cond do
        login.status == "complete" ->
          deliver(login)

        login.status == "denied" ->
          delete_then(login, {:ok, %{status: "denied"}})

        DateTime.compare(login.expires_at, now) != :gt ->
          delete_then(login, {:error, :login_expired})

        true ->
          {:ok, %{status: "pending"}}
      end
    end
  end

  # 429 slow_down when the app polls faster than `interval`.
  defp pace(login, now) do
    interval = Config.timeout(:login_interval_s)
    # A small allowance for network jitter between two polls.
    earliest = DateTime.add(now, -interval * 1000 + 250, :millisecond)

    query =
      from l in LoginRequest,
        where: l.id == ^login.id and (is_nil(l.last_polled_at) or l.last_polled_at <= ^earliest)

    case Repo.update_all(query, set: [last_polled_at: now]) do
      {1, _} -> :ok
      {0, _} -> if interval == 0, do: :ok, else: {:error, :slow_down}
    end
  end

  defp deliver(login) do
    case Repo.delete_all(
           from l in LoginRequest, where: l.id == ^login.id and l.status == "complete"
         ) do
      {1, _} ->
        account = Accounts.get(login.account_id)
        tokens = Tokens.issue_pair(account.id, nil)

        {:ok,
         %{
           status: "complete",
           tokens: tokens,
           account: Accounts.account_json(account, login.account_created)
         }}

      {0, _} ->
        {:error, :login_expired}
    end
  end

  defp delete_then(login, result) do
    Repo.delete_all(from l in LoginRequest, where: l.id == ^login.id)
    result
  end

  defp truncate_utf8(string, max_bytes) when byte_size(string) <= max_bytes, do: string

  defp truncate_utf8(string, max_bytes) do
    string
    |> String.graphemes()
    |> Enum.reduce_while("", fn g, acc ->
      if byte_size(acc) + byte_size(g) <= max_bytes, do: {:cont, acc <> g}, else: {:halt, acc}
    end)
  end

  defp ok_or({:ok, _} = ok, _code), do: ok
  defp ok_or(:error, code), do: {:error, code}
end
