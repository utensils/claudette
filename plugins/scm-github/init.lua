local M = {}

local function gh(args)
    local result = host.exec("gh", args)
    if result.code ~= 0 then
        error("gh failed: " .. result.stderr)
    end
    return host.json_decode(result.stdout)
end

-- gh would read anything starting with "-" as a flag, such as --admin.
local function checked_number(value)
    local number = tostring(value)
    if not string.match(number, "^[1-9]%d*$") then
        error("The pull request number must be a positive whole number.")
    end
    return number
end

-- A decoded JSON null is not nil, so every optional field is checked by type
-- before it is read.
local function non_empty_string(value)
    if type(value) == "string" and #value > 0 then return value end
    return nil
end

local function login_of(user)
    return type(user) == "table" and non_empty_string(user.login) or nil
end

-- Map each entry of `list` through `fn`, skipping nil results. Returns nil
-- instead of an empty table, which would reach the host as JSON `{}` and not
-- `[]` (see the note on labels in M.list_issues).
local function map_list(list, fn)
    if type(list) ~= "table" then return nil end
    local out = {}
    for _, item in ipairs(list) do
        local mapped = fn(item)
        if mapped ~= nil then table.insert(out, mapped) end
    end
    if #out == 0 then return nil end
    return out
end

-- Extra `gh pr list` fields for the project view. They are not requested for
-- the per-workspace branch lookup, which polls often and doesn't use them.
local REVIEW_FIELDS = "labels,assignees,reviewRequests,reviews,reviewDecision,"
    .. "additions,deletions,updatedAt,headRefOid,isCrossRepository,headRepositoryOwner"

-- Check results counted as failing; the same set M.ci_status reports as
-- "failure".
local FAILING = { FAILURE = true, ERROR = true, TIMED_OUT = true }

-- Reduce every review on a PR to one per person: their latest approval,
-- change request or dismissal, or their latest comment if they gave no
-- verdict. gh's own `latestReviews` keeps only the last review, so a comment
-- made after an approval would hide it. gh returns a PR's first 100 reviews.
--
-- Bodies are dropped: they are long, and the list is cached.
local VERDICTS = { APPROVED = true, CHANGES_REQUESTED = true, DISMISSED = true }

local function reviews_by_person(item)
    if type(item.reviews) ~= "table" then return nil end
    local author = login_of(item.author)
    local people, by_login = {}, {}
    for _, review in ipairs(item.reviews) do
        local login = login_of(review.author)
        local state = non_empty_string(review.state)
        -- PENDING is the user's own unsubmitted draft. Replying to a review
        -- comment also creates a review, so the PR's author is skipped.
        if login and state and state ~= "PENDING" and login ~= author then
            local submitted_at = non_empty_string(review.submittedAt)
            local kept = by_login[login]
            if not kept then
                kept = { login = login, state = state, submitted_at = submitted_at }
                by_login[login] = kept
                table.insert(people, kept)
            else
                local verdict = VERDICTS[state] or false
                local kept_verdict = VERDICTS[kept.state] or false
                -- RFC 3339 times in UTC sort as text.
                local newer = (submitted_at or "") >= (kept.submitted_at or "")
                if (verdict and not kept_verdict)
                    or (verdict == kept_verdict and newer)
                then
                    kept.state = state
                    kept.submitted_at = submitted_at
                end
            end
        end
    end
    -- An empty Lua table would reach the host as `{}`. "Nobody has reviewed"
    -- must arrive as `[]`, apart from a provider that doesn't report reviews.
    if #people == 0 then return host.json_decode("[]") end
    return people
end

local function add_review_fields(pr, item)
    pr.labels = map_list(item.labels, function(label)
        return { name = label.name, color = non_empty_string(label.color) or "" }
    end)
    pr.assignees = map_list(item.assignees, login_of)
    pr.requested_reviewers = map_list(item.reviewRequests, function(request)
        if request.__typename == "Team" then
            local name = non_empty_string(request.name)
            local slug = non_empty_string(request.slug) or name
            if not slug then return nil end
            return { login = slug, name = name, kind = "team" }
        end
        local login = login_of(request)
        return login and { login = login, kind = "user" }
    end)
    pr.latest_reviews = reviews_by_person(item)
    -- "" when the repository doesn't require reviews.
    pr.review_decision = non_empty_string(item.reviewDecision)
    if type(item.additions) == "number" then pr.additions = item.additions end
    if type(item.deletions) == "number" then pr.deletions = item.deletions end
    pr.updated_at = non_empty_string(item.updatedAt)
    pr.head_sha = non_empty_string(item.headRefOid)
    if type(item.isCrossRepository) == "boolean" then
        pr.is_fork = item.isCrossRepository
    end
    -- null when the fork has been deleted.
    pr.head_owner = login_of(item.headRepositoryOwner)
    if type(item.statusCheckRollup) == "table" then
        local failing = 0
        for _, check in ipairs(item.statusCheckRollup) do
            -- Check runs have a `conclusion`, commit statuses a `state`.
            if FAILING[check.conclusion] or FAILING[check.state] then
                failing = failing + 1
            end
        end
        pr.failing_checks = failing
    end
end

function M.list_pull_requests(args)
    -- Two call-sites:
    --   1. per-workspace branch lookup (args.branch set) — feeds the
    --      sidebar PR badge. Keep the existing --state all behaviour so
    --      a merged/closed PR on a branch still resolves.
    --   2. project-view aggregation (args.scope set, no branch) —
    --      always open PRs, filtered by scope.
    local limit = tostring(args.limit or 30)
    local project_view = args.scope ~= nil and not args.branch
    local fields = "number,title,state,url,author,headRefName,baseRefName,isDraft,statusCheckRollup,mergedAt"
    if project_view then
        fields = fields .. "," .. REVIEW_FIELDS
    end
    local gh_args = {
        "pr", "list",
        -- mergedAt lets the host tell a merge that belongs to the polling
        -- workspace from one it inherited via a branch-name collision (see
        -- src/scm/auto_archive.rs). It is null for unmerged PRs.
        "--json", fields,
        "--limit", limit,
    }
    if args.branch then
        table.insert(gh_args, "--state")
        table.insert(gh_args, "all")
        table.insert(gh_args, "--head")
        table.insert(gh_args, args.branch)
    elseif args.scope == "mine" then
        table.insert(gh_args, "--state")
        table.insert(gh_args, "open")
        table.insert(gh_args, "--author")
        table.insert(gh_args, "@me")
    elseif args.scope == "review_requested" then
        -- `gh pr list --search` overrides --state, so embed the filter.
        table.insert(gh_args, "--search")
        table.insert(gh_args, "is:open is:pr review-requested:@me")
    else
        -- Default scope = "open" (also matches a missing scope arg).
        table.insert(gh_args, "--state")
        table.insert(gh_args, "open")
    end
    local data = gh(gh_args)
    local prs = {}
    for _, item in ipairs(data) do
        local ci = nil
        if type(item.statusCheckRollup) == "table" and #item.statusCheckRollup > 0 then
            -- "SKIPPED" / "NEUTRAL" conclusions don't break "all pass":
            -- they're informational (workflow `if:` was false, action
            -- early-returned). Without this, a merged PR whose only
            -- non-success check was SKIPPED rolled up to "pending" and
            -- the PR card showed a phantom Running spinner.
            local all_pass = true
            local any_fail = false
            for _, check in ipairs(item.statusCheckRollup) do
                if check.conclusion == "FAILURE" then any_fail = true end
                if check.conclusion ~= "SUCCESS"
                    and check.conclusion ~= "SKIPPED"
                    and check.conclusion ~= "NEUTRAL"
                then
                    all_pass = false
                end
            end
            if any_fail then ci = "failure"
            elseif all_pass then ci = "success"
            else ci = "pending" end
        end
        local pr = {
            number = item.number,
            title = item.title,
            state = item.isDraft and "draft" or string.lower(item.state),
            url = item.url,
            author = item.author.login,
            branch = item.headRefName,
            base = item.baseRefName,
            draft = item.isDraft,
            ci_status = ci,
        }
        -- Assigned conditionally rather than inline: an unmerged PR's
        -- mergedAt is JSON null, and leaving the key absent is the shape the
        -- host's Option<String> expects regardless of how null decodes.
        if type(item.mergedAt) == "string" and #item.mergedAt > 0 then
            pr.merged_at = item.mergedAt
        end
        if project_view then add_review_fields(pr, item) end
        table.insert(prs, pr)
    end
    return prs
end

-- The host this repository lives on, or nil if it can't be determined.
local function repo_host()
    local url = non_empty_string(gh({ "repo", "view", "--json", "url" }).url)
    local host = url and string.match(url, "^https?://([^/]+)/")
    -- Passed on as an argument, so accept nothing but a plain hostname.
    if host and string.match(host, "^%w[%w%.%-]*$") then return host end
    return nil
end

-- The signed-in user, so the project view can mark "you". `gh api` ignores
-- the repository and defaults to github.com, where the login can differ from
-- the one on a GitHub Enterprise host, so the host is always passed.
function M.current_user(_args)
    local host = repo_host()
    if not host then return {} end
    return { login = login_of(gh({ "api", "--hostname", host, "user" })) }
end

function M.list_issues(args)
    -- `gh issue list` excludes pull requests (unlike the REST /issues
    -- endpoint), so no extra filtering is needed. State defaults to
    -- open; callers can override via args.state.
    local limit = tostring(args.limit or 25)
    local state = args.state or "open"
    local gh_args = {
        "issue", "list",
        "--state", state,
        "--limit", limit,
        "--json", "number,title,url,state,author,labels,comments,createdAt,updatedAt",
    }
    -- Three scope options surface on the Issues tab:
    --   "mine"     → authored by the current user (--author @me)
    --   "assigned" → assigned to the current user (--assignee @me)
    --   anything else (incl. nil) → no extra filter ("Open")
    if args.scope == "mine" then
        table.insert(gh_args, "--author")
        table.insert(gh_args, "@me")
    elseif args.scope == "assigned" then
        table.insert(gh_args, "--assignee")
        table.insert(gh_args, "@me")
    end
    local ok, data = pcall(gh, gh_args)
    if not ok then
        error(data)
    end
    local issues = {}
    for _, item in ipairs(data) do
        local labels = {}
        for _, lbl in ipairs(item.labels or {}) do
            table.insert(labels, {
                name = lbl.name,
                color = lbl.color or "",
            })
        end
        local author = nil
        if item.author and item.author.login then
            author = item.author.login
        end
        -- `gh issue list --json comments` returns the comments array
        -- itself, not a count. Use the array length so we send Rust a
        -- u32 (passing a table here makes the Issue fail to deserialize
        -- on the Rust side and silently drops every row).
        local comment_count = 0
        if type(item.comments) == "table" then
            comment_count = #item.comments
        elseif type(item.comments) == "number" then
            comment_count = item.comments
        end
        local issue = {
            number = item.number,
            title = item.title,
            url = item.url,
            state = string.lower(item.state or "open"),
            author = author,
            comment_count = comment_count,
            created_at = item.createdAt or "",
            updated_at = item.updatedAt or "",
        }
        -- mlua serializes empty Lua tables as JSON `{}` not `[]`, which
        -- fails Rust's Vec<IssueLabel> deserialization and silently
        -- drops the entire issue. Only attach `labels` when we have at
        -- least one entry; missing key + serde default = empty vec.
        if #labels > 0 then
            issue.labels = labels
        end
        table.insert(issues, issue)
    end
    return issues
end

function M.get_pull_request(args)
    local data = gh({
        "pr", "view", checked_number(args.number),
        "--json", "number,title,state,url,author,headRefName,baseRefName,isDraft,statusCheckRollup,mergedAt,headRefOid,isCrossRepository,headRepositoryOwner",
    })
    local ci = nil
    if data.statusCheckRollup and #data.statusCheckRollup > 0 then
        -- Mirrors the rollup in M.list_pull_requests above; see the
        -- comment there for why SKIPPED/NEUTRAL conclusions don't break
        -- "all pass".
        local all_pass = true
        local any_fail = false
        for _, check in ipairs(data.statusCheckRollup) do
            if check.conclusion == "FAILURE" then any_fail = true end
            if check.conclusion ~= "SUCCESS"
                and check.conclusion ~= "SKIPPED"
                and check.conclusion ~= "NEUTRAL"
            then
                all_pass = false
            end
        end
        if any_fail then ci = "failure"
        elseif all_pass then ci = "success"
        else ci = "pending" end
    end
    local pr = {
        number = data.number,
        title = data.title,
        state = data.isDraft and "draft" or string.lower(data.state),
        url = data.url,
        author = data.author.login,
        branch = data.headRefName,
        base = data.baseRefName,
        draft = data.isDraft,
        ci_status = ci,
    }
    if type(data.mergedAt) == "string" and #data.mergedAt > 0 then
        pr.merged_at = data.mergedAt
    end
    -- What a review workspace needs: the exact head commit, and whether it
    -- comes from a fork. `is_fork` is only set from a real boolean; the host
    -- treats a missing one as a fork.
    if type(data.headRefOid) == "string" then
        pr.head_sha = data.headRefOid
    end
    if type(data.isCrossRepository) == "boolean" then
        pr.is_fork = data.isCrossRepository
    end
    if type(data.headRepositoryOwner) == "table"
        and type(data.headRepositoryOwner.login) == "string"
    then
        pr.head_owner = data.headRepositoryOwner.login
    end
    -- `state` says "draft" for a draft that was closed, too.
    pr.is_open = data.state == "OPEN"
    return pr
end

-- The URL and number of a newly created PR. gh prints the URL on a line of its
-- own on stdout. (The URL of a PR that already existed goes to stderr.)
local function created_pr(stdout)
    local url, number
    for line in string.gmatch(stdout or "", "[^\r\n]+") do
        local found, digits = string.match(line, "^%s*(https?://%S+/pull/(%d+))%s*$")
        if found then
            url, number = found, tonumber(digits)
        end
    end
    return url, number
end

-- Makes one network call. `gh pr create` has no `--json`: it prints the new
-- PR's URL, and the rest is known without asking GitHub again. A second call
-- that hung would use up the operation's time limit, and lose the new PR.
function M.create_pull_request(args)
    -- The head is always the workspace's branch, named explicitly so gh never
    -- falls back to whatever the checkout it runs in has checked out.
    if type(args.branch) ~= "string" or args.branch == "" then
        error("create_pull_request needs the workspace branch")
    end
    local gh_args = {
        "pr", "create",
        "--title", args.title,
        "--body", args.body,
        "--base", args.base,
        "--head", args.branch,
    }
    if args.draft then
        table.insert(gh_args, "--draft")
    end
    local result = host.exec("gh", gh_args)
    local url, number = created_pr(result.stdout)
    -- gh can create the PR, print its URL and still fail on a later step, so
    -- the URL counts for more than the exit code.
    if not url then
        if result.code ~= 0 then
            error("gh failed: " .. result.stderr)
        end
        error("The pull request was created, but gh did not print its URL. "
            .. "Check GitHub before trying again.")
    end

    return {
        number = number,
        title = args.title,
        state = args.draft and "draft" or "open",
        url = url,
        author = "",
        branch = args.branch,
        base = args.base,
        draft = args.draft or false,
    }
end

-- `gh pr merge` has no `--json` either, so the PR is read back afterwards.
function M.merge_pull_request(args)
    local number = checked_number(args.number)
    local result = host.exec("gh", { "pr", "merge", number, "--merge" })
    if result.code ~= 0 then
        error("gh failed: " .. result.stderr)
    end

    local ok, data = pcall(gh, {
        "pr", "view", number,
        "--json", "number,title,state,url",
    })
    if not ok or type(data) ~= "table" or type(data.state) ~= "string" then
        host.log("warn", "gh accepted merging PR " .. number .. " but could not read it back: " .. tostring(data))
        error("GitHub accepted the merge, but the pull request could not be read back. "
            .. "Check its state on GitHub.")
    end
    return {
        number = data.number,
        title = data.title,
        -- Still "open" when the base branch has a merge queue: gh succeeds
        -- once the PR is queued.
        state = string.lower(data.state),
        url = data.url,
        author = "",
        branch = "",
        base = "",
        draft = false,
    }
end

-- Normalize GitHub check state to canonical CiCheckStatus values.
-- gh's `pr checks` reports check-run conclusions; values seen in the
-- wild include SUCCESS, FAILURE, PENDING, CANCELLED, ERROR, EXPECTED,
-- STALE, SKIPPED, NEUTRAL, ACTION_REQUIRED, TIMED_OUT.
--
-- Mapping onto Rust's CiCheckStatus enum:
--   SUCCESS                          → "success"
--   FAILURE / ERROR / TIMED_OUT      → "failure"
--   CANCELLED                        → "cancelled"
--   SKIPPED / NEUTRAL                → "skipped"  (didn't actually run / no-op result)
--   PENDING / EXPECTED / STALE / etc → "pending" (in-flight or queued)
--
-- NEUTRAL is grouped with SKIPPED because GitHub uses it for actions
-- that ran but produced no signal (e.g. a workflow that early-returns
-- on a path filter mismatch); to the reviewer that's "didn't run", not
-- "passed". Previously both SKIPPED and NEUTRAL fell through to
-- "pending", so merged PRs displayed phantom "Running" checks.
local function normalize_check_status(state)
    local s = string.upper(state or "")
    if s == "SUCCESS" then return "success" end
    if s == "FAILURE" or s == "ERROR" or s == "TIMED_OUT" then return "failure" end
    if s == "CANCELLED" or s == "CANCELED" then return "cancelled" end
    if s == "SKIPPED" or s == "NEUTRAL" then return "skipped" end
    return "pending"
end

-- `args.number` names the PR directly (review workspaces, whose own branch
-- is not the PR's); otherwise the PR is found by `args.branch`.
function M.ci_status(args)
    local pr = args.number and checked_number(args.number) or tostring(args.branch)
    local ok, data = pcall(gh, {
        "pr", "checks", pr,
        "--json", "name,state,link,startedAt",
    })
    if not ok then
        local message = tostring(data)
        local level = "warn"
        if string.find(message, "no pull requests found", 1, true) then
            level = "debug"
        end
        host.log(level, "ci_status failed for branch " .. tostring(args.branch) .. ": " .. message)
        return {}
    end
    local checks = {}
    for _, item in ipairs(data) do
        table.insert(checks, {
            name = item.name,
            status = normalize_check_status(item.state),
            url = item.link,
            started_at = item.startedAt,
        })
    end
    return checks
end

local MAX_LOG_CHARS = 4000
-- Hard cap on how many failing runs we fetch logs for in one poll
-- tick. Each `gh run view --log-failed` is a sequential network call,
-- and the SCM polling semaphore caps workspace concurrency but not
-- per-workspace fan-out. 3 is enough for typical CI fan-out without
-- stretching a single poll into minutes.
local MAX_FAILED_RUNS = 3

local function fetch_run_log(run, logs)
    local result = host.exec("gh", {
        "run", "view", tostring(run.databaseId), "--log-failed",
    })
    if result.code ~= 0 then
        host.log("warn", "ci_failure_logs failed for GitHub run "
            .. tostring(run.databaseId) .. ": " .. tostring(result.stderr or ""))
        return
    end
    local log_text = result.stdout or ""
    if #log_text > MAX_LOG_CHARS then
        -- Take tail: CI errors are at the end of the log.
        log_text = string.sub(log_text, -MAX_LOG_CHARS)
    end
    if #log_text > 0 then
        table.insert(logs, {
            check_name = run.name,
            log = log_text,
            url = run.url,
        })
    end
end

function M.ci_failure_logs(args)
    local ok, runs = pcall(gh, {
        "run", "list",
        "--branch", args.branch,
        "--status", "failure",
        "--json", "databaseId,name,url",
        "--limit", "10",
    })
    if not ok then
        return {}
    end

    local wanted = {}
    for _, name in ipairs(args.failed_checks or {}) do
        wanted[name] = true
    end
    local has_wanted = next(wanted) ~= nil

    local logs = {}
    for _, run in ipairs(runs) do
        if #logs >= MAX_FAILED_RUNS then break end
        if (not has_wanted) or wanted[run.name] then
            fetch_run_log(run, logs)
        end
    end

    -- Fallback: `gh pr checks` returns job/check names while `gh run
    -- list` returns workflow names, so exact-name matching often
    -- misses (e.g. job "Lint" inside workflow "CI"). When we know
    -- there were failed checks but matched none, pull logs from the
    -- most recent failed runs as a best-effort signal.
    if has_wanted and #logs == 0 then
        for _, run in ipairs(runs) do
            if #logs >= MAX_FAILED_RUNS then break end
            fetch_run_log(run, logs)
        end
    end

    return logs
end

return M
