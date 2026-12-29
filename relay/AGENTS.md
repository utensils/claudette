# Relay (`relay/`)

The optional Claudette relay: a Phoenix service that lets signed-in users reach their own machines and their teams' machines from anywhere. It is self-hosted and off by default; with no relay configured the app behaves exactly as without it. The wire contract is `relay/PROTOCOL.md`; read it before changing anything a client can see.

## Commands

From the repo root (the Makefile runs these through `mise exec` or the Nix devshell):

```bash
make relay-setup            # deps.get + create and migrate the dev database
make relay-check            # format check, compile --warnings-as-errors (MIX_ENV=test), tests (CI: Relay)
make relay-check T=test/claudette_relay_web/controllers/capability_controller_test.exs
make relay-dev              # run on PORT (default 4000)
make relay-e2e              # end to end with the Rust client and a headless host (below)
docker build relay/         # release image; never push it
```

`make check` is app-only and does not run the relay; run `make relay-check` when you touch `relay/`.

Toolchain: Erlang/OTP and Elixir are pinned in `relay/mise.toml` (not the root file, so app targets never install them; `make relay-setup` trusts it). Keep that pin, the `Relay` job in `.github/workflows/ci.yml` and the `ARG`s in `relay/Dockerfile` on the same versions.

## Database

Dev and test use a local Postgres on `localhost:5432`, user `postgres`, databases `claudette_relay_dev` and `claudette_relay_test` (`config/dev.exs`, `config/test.exs`). Production reads everything from the environment in `config/runtime.exs`; see "Self-hosting" in `README.md` for the variables.

## Layout

- `lib/claudette_relay/`: contexts. `Accounts` (invites, recovery), `Tokens`, `TokenOps` (5.4), `Nonces`, `Oidc`, `Devices` (the log and its rules), `Enrolments`, `Realtime` (signalling; `Realtime.Signaling` holds pending connects), `Teams` (12: teams, sharing, invites; `team:<id>` presence lives in `TeamChannel`), `Pipe` (one `Pipe.Server` per pipe, `Pipe.Quota`), `RateLimit`, `Sweeper` (deletes expired rows). `Push` (13: token registration, own-account wakes; `Push.Notifications` builds the only payloads, `Push.Sender` picks `PigeonSender` or the in-memory `TestSender`, `Push.LogRedaction` keeps credentials out of logs, `Push.ApnsKey` checks the APNs key at boot, `Push.Supervisor` isolates the senders so a failing provider never takes the relay down). `Mailbox` (21: items, deliveries, the addressing rule of 21.8, caps, fetch counts, the sent list, clean-up on revocation and expiry; bodies go through `Mailbox.Storage`, a behaviour with the disk backend `Mailbox.DiskStorage` under `RELAY_MAILBOX_DIR`, so an object store can replace it). `Pages` (22: signed publish, republish and unpublish, listing, reports, takedown; `Pages.ContentHost` holds the content origin, its same-host check and the document policy; `PagesCli` backs `bin/pages` and the `relay.pages.*` mix tasks). `Capabilities` builds the `/.well-known/claudette-relay` document.
- `lib/claudette_relay/protocol/`: wire encodings (`Encoding`, strict base64url), keys and signature checks (`Keys`), and the fixed binary layouts (`Layouts`). Every layout has a test vector from `PROTOCOL.md` 19.
- `lib/claudette_relay_web/content_endpoint.ex` and `content/`: the pages content host (22.2), a second endpoint with no session, cookies, parsers or request-path logging; a plain plug router (`Content.Router`), the headers on every response (`Content.Headers`) and the fixed pages (`Content.HTML`). The reader script and stylesheet are `priv/content/`; `test/js/reader_test.js` checks the script against the 19 vector.
- `lib/claudette_relay_web/`: endpoint, router, controllers, `channels/` (the control socket), `pipe_socket.ex` (the blind pipe, a plain `WebSock` handler) and `errors.ex` (every error code and status). Unversioned well-known paths (`/.well-known/claudette-relay`, `/healthz`) sit at the root scope; versioned API paths go under the prefixes `PROTOCOL.md` names.
- `config/config.exs`: timeouts, policy limits and rate limits as keyword lists (`:timeouts`, `:policy`, `:rate_limits`), so tests can override one entry. `config/runtime.exs`: all production config, from env.
- `rel/`, `Dockerfile`: the release (`bin/server`, `bin/migrate`, `bin/invite`, `bin/pages`).

## Invariants

- Every exactly-once action (invite, team invite and ticket redeem, refresh rotation, nonce use, enrolment approve and poll, OIDC transitions, pipe ticket claim) is one conditional `UPDATE` or `DELETE ... RETURNING`, or one call into a single process. Keep it that way; `test/claudette_relay/concurrency_test.exs` races each one outside the sandbox.
- Appends to a device log take the account row `FOR UPDATE`; a unique index on `(account_id, epoch, seq)` backs it up.
- No token outlives its device. Every token issuance takes the account row `FOR SHARE` (`Tokens.lock_account_shared/1`) and re-checks that the device is active, so it serializes with a revoke append. A device's sign-in tokens are bound to it in the transaction that inserts it (`:after_insert` of `Devices.append/3`, `post_root`), never afterwards. A sign-in request is taken once (`Enrolments.insert_signin/3`): every active device sees it, and a copy posted with other tokens would get those bound. Its enrolment row is the record, so a row stays until it expires or its device is known. Lock order everywhere: account, then devices, then tokens. Do not lock a device row first: a token insert already holds `KEY SHARE` on the account through its foreign key, so that order deadlocks against an append.
- A revoke's side effects (`Devices.revoked/2`) may fail, so no new use of a token, socket or ticket relies on them. `Plugs.Bearer` (the mailbox: its controller), `UserSocket`, every channel join, every `device:` event and every pipe ticket claim re-check the device row (`Devices.active_in_account?/2`, `ActiveDevice`). Each side effect, and the announcement of the new head, runs on its own: one that fails is logged, the rest still run and the caller gets its reply. A control socket that only listens re-checks every `socket_recheck_ms` (`UserSocket`), so a missed close reaches it by then; a pipe already paired still relies on the side effects alone (until its caps). A failed lookup is not "inactive": a join or event then drops the socket with `1013` and no reply, because the client forgets a topic whose join is refused; the periodic re-check keeps the socket and asks again. Any other lookup in a `join/3` goes through `ActiveDevice.join_lookup/2` for the same reason. A new authenticated entry point does the same; `revoked_device_test.exs` covers each.
- Team locks. Membership changes (create, redeem, leave, remove), invite creation and rename lock the team row `FOR UPDATE`. Create and redeem first lock the joining account's row `FOR NO KEY UPDATE`, so `teams_per_account` is exact: the order is account, then team. That mode conflicts with appends and recovery (`FOR UPDATE`) and with token issuance (`FOR SHARE`), none of which touch team tables, and not with the `KEY SHARE` that foreign-key inserts take, so no cycle forms. Never take a team lock while holding an account lock from an append, a recovery or a token issuance. A redeem also takes the inviter's account row `FOR KEY SHARE` (after the team row) before checking that the inviter device is active, so a revoke append or recovery in flight commits first. `KEY SHARE` conflicts only with `FOR UPDATE`; crossed redeems (each the other's inviter) hold `NO KEY UPDATE` on their own account and `KEY SHARE` on the other's, which are compatible. Team-side invite deletes (removal, redeem) touch only unexpired rows; expired ones belong to the sweeper. `team_share_device` and `team_invite_decline` take no team lock: a share insert needs the membership row through its foreign key, and a decline is one conditional `UPDATE`. Shared devices and invites cascade from the membership row, so a removal is one `DELETE`; reads filter shared devices by active device and current epoch instead of cleaning them up on revoke.
- Team presence is per team (B8). A team channel subscribes to its internal removal, share and `connectable` topics in `join/3`, **before** checking membership, so a change that commits in between still reaches it.
- Pipe flow control: a pipe end stops reading its socket once more than `pipe_inflight_bytes` are queued for its peer, and resumes at half. Every frame is charged its payload plus 64 bytes (to the in-flight counter, the byte cap and the daily quota), so empty frames are not free. While waiting, an end whose peer may be waiting on it (more than half the limit queued towards it) writes the peer's queued frames in one push instead of reading more input. Never forward a frame without charging it.
- Mailbox locks. A post writes its body to storage before its transaction (no lock is held during the write; every refusal, and an identical racing re-post, deletes it, and the sweeper deletes bodies over an hour old that no item names). In the transaction it takes the sender account row `FOR SHARE` (like token issuance, so it serialises with a revoke append or recovery), then the recipients' account rows `FOR SHARE` in ascending id order, then transaction-scoped advisory locks on the sender account and on each recipient device, in ascending lock-key order, so the caps of 21.10 are exact; it then re-checks the addressing rule, so a post never keeps a delivery to a device revoked before it committed. Item rows are always locked before delivery rows: ack and withdraw lock the item row `FOR UPDATE` and then delete deliveries, so an item loses its last delivery and is deleted in one step, while revocation clean-up (`Mailbox.delete_for_devices/1`) and the sweeper run each delete as its own statement, never one transaction, so none holds a delivery while waiting for an item. A fetch is one conditional `UPDATE` of the delivery's `fetch_count`. Bodies are deleted only after their rows' delete commits; every read filters on `expires_at`, so an expired item is gone before the sweeper reaches it.
- The sweeper must not change a response. A table whose lookups give expired rows a distinct code (tokens, tickets) keeps those rows past `expires_at`.
- In-memory state (rate limits, quotas, presence, signalling, pipes) is single-node. The relay refuses to boot with `DNS_CLUSTER_QUERY` set.

## Rules

- **The relay never enforces roles.** Roles are granted and checked on the host for every call. The relay routes, stores signed records and forwards opaque bytes; it does not decide what a guest may do.
- **Never store or log plaintext session content.** The pipe forwards encrypted frames it cannot read. Do not decode, inspect, persist or log frame payloads, mailbox items or push contents.
- **No page ids in logs.** Page ids, page content and link fragments are secrets (PROTOCOL.md 22.1). The relay origin answers `/p/...` and `/l/...` before its request log (`Plugs.NoPagePaths`); the content host logs no path. `pages_log_secrecy_test.exs` checks both.
- **No secrets in logs.** Never log tokens, invite codes, tickets, `SECRET_KEY_BASE`, `DATABASE_URL`, push credentials or request bodies that carry them. Add new sensitive params to `:filter_parameters` when you introduce them.
- **No secrets in the repo.** `config/dev.exs` and `config/test.exs` carry fixed, labelled non-secret values only; production values come from the environment.
- **Capability flags are honest.** A feature is reported `true` only when it is switched on and implemented (`ClaudetteRelay.Capabilities`). When you implement a feature, add it to `@implemented` in the same change and test it.
- **Protocol first.** A change to anything on the wire updates `relay/PROTOCOL.md` in the same PR, and keeps older clients inside the stated compatibility window working.
- Migrations: generate with `mix ecto.gen.migration`; never edit a migration that has shipped in a `relay-v*` release.
- Commits that touch only `relay/` feed the relay's own release line (component `relay`, tags `relay-vX.Y.Z`) and stay out of the app changelog.

## Testing

- Controller tests use `ClaudetteRelayWeb.ConnCase`; data tests use `ClaudetteRelay.DataCase` (SQL sandbox). Tests that change application env are `async: false` and restore it with `on_exit`.
- `ClaudetteRelay.RelayCase` is for anything that spans processes (channels, pipes, the endpoint): shared sandbox, limiter and quota reset, `start_listener/0` for a real Bandit port, and `put_keyword/2` to shorten a timeout. `ClaudetteRelay.WsClient` is a blocking WebSocket client; `ClaudetteRelay.MockIdp` is an OpenID provider served inside the suite; `ClaudetteRelay.TestDevice` plays a client device.
- Every endpoint gets a test. Every protection (auth, caps, quotas, capability gating) gets a test that fails when the protection is removed.

### End to end (`make relay-e2e`)

`scripts/relay-e2e.sh` runs this relay for real against the Rust client (#1123). It needs the local Postgres above, plus `psql`, `curl`, `lsof` and `python3`. It:

1. builds `src-server/tests/relay_e2e/`;
2. creates a throwaway database `claudette_relay_e2e_<time>_<pid>_<random>` (through `RELAY_DEV_DATABASE`, read by `config/dev.exs`), refuses to go on unless the relay's repo actually resolves to that name (an older checkout that ignores the variable would otherwise use, and clean up, the shared dev database), migrates it and mints an invite code;
3. starts the relay (`MIX_ENV=dev`, `RELAY_FEATURE_PIPE`, `RELAY_FEATURE_INVITE_CODES` and `RELAY_FEATURE_PAGES` on, `RELAY_ORIGIN=http://127.0.0.1:<free port>`, and the pages content host as a second origin, `CONTENT_HOST=http://localhost:<another free port>`, passed to the suite as `RELAY_E2E_CONTENT_URL`) in its own process group and waits until `/healthz` answers from a listener in that process group;
4. runs the suite (`cargo test ... -- --ignored --test-threads=1`) and fails if no test ran;
5. on any exit, including Ctrl-C or TERM, stops the test run's and the relay's process groups and drops the database by its exact name. Logs are kept, and their path printed, only on failure.

Each device in the suite is its own `RelayClient` with its own data directory and an in-memory keychain (`MemoryStore`); the user's keychain is never touched. The host is `claudette-server`'s relay host (`start_relay_host_with`) over a real `StandaloneHost`. The suite covers invite sign-in, root enrolment, a server enrolled by ticket code and a laptop by QR (fingerprints compared on both sides), presence, a relayed session as Owner running `load_initial_data`, a revocation that ends a live session, another account's device refused by its own client (its log does not list the host), and key substitution: it inserts a forged add record straight into `device_log_entries`, as a compromised relay would, and checks that both devices refuse the log (`SignerNotActive`); it also swaps the whole log for one under another root, which the devices refuse as an identity change. It prints the time to the first RPC over the pipe. Invite with role (#1129) and the direct upgrade (#1120) are marked `SKIPPED` until they land.

Pass `RELAY_E2E_TESTS="--exact <test name>"` to run one test, and `RELAY_DIR=<path>` to run another relay checkout. The `Relay e2e` CI job runs it on every app or relay change; the `Relay skew` job runs the same suite against the last `relay-v*` release once one exists.

## Elixir, Phoenix and Ecto guidelines

The rules below come from the Phoenix 1.8 generator. The relay has no HTML or LiveView yet; ignore LiveView-specific advice until an admin UI exists.

<!-- usage-rules-start -->

<!-- phoenix:elixir-start -->
## Elixir guidelines

- Elixir lists **do not support index based access via the access syntax**

  **Never do this (invalid)**:

      i = 0
      mylist = ["blue", "green"]
      mylist[i]

  Instead, **always** use `Enum.at`, pattern matching, or `List` for index based list access, ie:

      i = 0
      mylist = ["blue", "green"]
      Enum.at(mylist, i)

- Elixir variables are immutable, but can be rebound, so for block expressions like `if`, `case`, `cond`, etc
  you *must* bind the result of the expression to a variable if you want to use it and you CANNOT rebind the result inside the expression, ie:

      # INVALID: we are rebinding inside the `if` and the result never gets assigned
      if connected?(socket) do
        socket = assign(socket, :val, val)
      end

      # VALID: we rebind the result of the `if` to a new variable
      socket =
        if connected?(socket) do
          assign(socket, :val, val)
        end

- **Never** nest multiple modules in the same file as it can cause cyclic dependencies and compilation errors
- **Never** use map access syntax (`changeset[:field]`) on structs as they do not implement the Access behaviour by default. For regular structs, you **must** access the fields directly, such as `my_struct.field` or use higher level APIs that are available on the struct if they exist, `Ecto.Changeset.get_field/2` for changesets
- Elixir's standard library has everything necessary for date and time manipulation. Familiarize yourself with the common `Time`, `Date`, `DateTime`, and `Calendar` interfaces by accessing their documentation as necessary. **Never** install additional dependencies unless asked or for date/time parsing (which you can use the `date_time_parser` package)
- Don't use `String.to_atom/1` on user input (memory leak risk)
- Predicate function names should not start with `is_` and should end in a question mark. Names like `is_thing` should be reserved for guards
- Elixir's builtin OTP primitives like `DynamicSupervisor` and `Registry`, require names in the child spec, such as `{DynamicSupervisor, name: MyApp.MyDynamicSup}`, then you can use `DynamicSupervisor.start_child(MyApp.MyDynamicSup, child_spec)`
- Use `Task.async_stream(collection, callback, options)` for concurrent enumeration with back-pressure. The majority of times you will want to pass `timeout: :infinity` as option

## Mix guidelines

- Read the docs and options before using tasks (by using `mix help task_name`)
- To debug test failures, run tests in a specific file with `mix test test/my_test.exs` or run all previously failed tests with `mix test --failed`
- `mix deps.clean --all` is **almost never needed**. **Avoid** using it unless you have good reason

## Test guidelines

- **Always use `start_supervised!/1`** to start processes in tests as it guarantees cleanup between tests
- **Avoid** `Process.sleep/1` and `Process.alive?/1` in tests
  - Instead of sleeping to wait for a process to finish, **always** use `Process.monitor/1` and assert on the DOWN message:

      ref = Process.monitor(pid)
      assert_receive {:DOWN, ^ref, :process, ^pid, :normal}

   - Instead of sleeping to synchronize before the next call, **always** use `_ = :sys.get_state/1` to ensure the process has handled prior messages
<!-- phoenix:elixir-end -->

<!-- phoenix:phoenix-start -->
## Phoenix guidelines

- Remember Phoenix router `scope` blocks include an optional alias which is prefixed for all routes within the scope. **Always** be mindful of this when creating routes within a scope to avoid duplicate module prefixes.

- You **never** need to create your own `alias` for route definitions! The `scope` provides the alias, ie:

      scope "/admin", AppWeb.Admin do
        pipe_through :browser

        live "/users", UserLive, :index
      end

  the UserLive route would point to the `AppWeb.Admin.UserLive` module

- `Phoenix.View` no longer is needed or included with Phoenix, don't use it
<!-- phoenix:phoenix-end -->

<!-- phoenix:ecto-start -->
## Ecto Guidelines

- **Always** preload Ecto associations in queries when they'll be accessed in templates, ie a message that needs to reference the `message.user.email`
- Remember `import Ecto.Query` and other supporting modules when you write `seeds.exs`
- `Ecto.Schema` fields always use the `:string` type, even for `:text`, columns, ie: `field :name, :string`
- `Ecto.Changeset.validate_number/2` **DOES NOT SUPPORT the `:allow_nil` option**. By default, Ecto validations only run if a change for the given field exists and the change value is not nil, so such as option is never needed
- You **must** use `Ecto.Changeset.get_field(changeset, :field)` to access changeset fields
- Fields which are set programmatically, such as `user_id`, must not be listed in `cast` calls or similar for security purposes. Instead they must be explicitly set when creating the struct
- **Always** invoke `mix ecto.gen.migration migration_name_using_underscores` when generating migration files, so the correct timestamp and conventions are applied
<!-- phoenix:ecto-end -->

<!-- usage-rules-end -->