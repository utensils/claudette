local M = {}

local function glab(args)
    local result = host.exec("glab", args)
    if result.code ~= 0 then
        error("glab failed: " .. result.stderr)
    end
    return host.json_decode(result.stdout)
end

-- glab would read anything starting with "-" as a flag, such as --yes.
local function checked_number(value)
    local number = tostring(value)
    if not string.match(number, "^[1-9]%d*$") then
        error("The merge request number must be a positive whole number.")
    end
    return number
end

-- Copy glab's merged_at onto a canonical PullRequest table, if present.
-- The host uses it to tell a merge that belongs to the polling workspace
-- from one it inherited via a branch-name collision (see
-- src/scm/auto_archive.rs). Assigned conditionally rather than inline so an
-- unmerged MR leaves the key absent, which is what the host's
-- Option<String> expects regardless of how JSON null decodes.
local function with_merged_at(pr, data)
    if type(data.merged_at) == "string" and #data.merged_at > 0 then
        pr.merged_at = data.merged_at
    end
    return pr
end

-- A decoded JSON null is not nil, so every optional field is checked by type
-- before it is read.
local function non_empty_string(value)
    if type(value) == "string" and #value > 0 then return value end
    return nil
end

local function username_of(user)
    return type(user) == "table" and non_empty_string(user.username) or nil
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

-- Fill the project view's extra fields from what `glab mr list` already
-- returns. The list has no approvals, diff size, or pipeline results, and
-- filling them would take a request per MR, so they stay absent.
local function add_review_fields(pr, item)
    -- Labels are strings or objects depending on the glab version.
    pr.labels = map_list(item.labels, function(label)
        if type(label) == "table" then
            local color = non_empty_string(label.color) or ""
            return { name = label.name, color = (string.gsub(color, "^#", "")) }
        end
        return { name = tostring(label), color = "" }
    end)
    pr.assignees = map_list(item.assignees, username_of)
    -- GitLab keeps a reviewer listed after they review, and the list doesn't
    -- say whether they have.
    pr.requested_reviewers = map_list(item.reviewers, function(reviewer)
        local login = username_of(reviewer)
        return login and { login = login, kind = "user" }
    end)
    pr.updated_at = non_empty_string(item.updated_at)
    pr.head_sha = non_empty_string(item.sha)
    -- source_project_id is null once the fork is deleted: leave it unknown.
    if type(item.source_project_id) == "number"
        and type(item.target_project_id) == "number"
    then
        pr.is_fork = item.source_project_id ~= item.target_project_id
    end
end

function M.list_pull_requests(args)
    -- Two call-sites: per-branch sidebar lookup (args.branch) and the
    -- repo-wide project-view aggregation (args.scope). Match the
    -- semantics of the GitHub plugin so the Rust side sees one shape.
    local limit = tostring(args.limit or 30)
    local glab_args = {
        "mr", "list",
        "--output", "json",
        "--per-page", limit,
    }
    if args.branch then
        -- All-state for the badge: a merged/closed MR on a branch
        -- should still resolve.
        table.insert(glab_args, "--all")
        table.insert(glab_args, "--source-branch")
        table.insert(glab_args, args.branch)
    elseif args.scope == "mine" then
        -- Not `--mine`: that means assigned to me.
        table.insert(glab_args, "--author")
        table.insert(glab_args, "@me")
    elseif args.scope == "review_requested" then
        table.insert(glab_args, "--reviewer")
        table.insert(glab_args, "@me")
    end
    -- Without a state flag glab lists open MRs. Its `--opened` flag is
    -- deprecated, and older versions print that notice into the JSON.
    local data = glab(glab_args)
    local prs = {}
    for _, item in ipairs(data) do
        local pr = with_merged_at({
            number = item.iid,
            title = item.title,
            state = item.state == "opened" and "open" or item.state,
            url = item.web_url,
            author = item.author.username,
            branch = item.source_branch,
            base = item.target_branch,
            draft = item.draft or false,
        }, item)
        if args.scope and not args.branch then add_review_fields(pr, item) end
        table.insert(prs, pr)
    end
    return prs
end

-- The signed-in user, so the project view can mark "you".
function M.current_user(_args)
    return { login = username_of(glab({ "api", "user" })) }
end

function M.list_issues(args)
    local limit = tostring(args.limit or 25)
    local state = args.state or "open"
    local glab_args = {
        "issue", "list",
        "--per-page", limit,
        "--output", "json",
    }
    -- glab lists open issues by default; its `--opened` flag is deprecated,
    -- and older versions print that notice into the JSON.
    if state == "closed" then
        table.insert(glab_args, "--closed")
    elseif state ~= "open" then
        table.insert(glab_args, "--all")
    end
    -- Mirror the GitHub plugin's three Issues-tab scopes:
    --   "mine"     → `--author @me` (glab's `--mine` means assigned to me)
    --   "assigned" → `--assignee @me`
    --   anything else → no extra filter ("Open")
    if args.scope == "mine" then
        table.insert(glab_args, "--author")
        table.insert(glab_args, "@me")
    elseif args.scope == "assigned" then
        table.insert(glab_args, "--assignee")
        table.insert(glab_args, "@me")
    end
    local ok, data = pcall(glab, glab_args)
    if not ok then
        error(data)
    end
    local issues = {}
    for _, item in ipairs(data) do
        local labels = {}
        -- glab returns labels as either an array of strings or an array of
        -- objects depending on version; normalize both shapes.
        for _, lbl in ipairs(item.labels or {}) do
            if type(lbl) == "table" then
                table.insert(labels, {
                    name = lbl.name or "",
                    color = (lbl.color and string.gsub(lbl.color, "^#", "")) or "",
                })
            else
                table.insert(labels, { name = tostring(lbl), color = "" })
            end
        end
        local author = nil
        if item.author and item.author.username then
            author = item.author.username
        end
        local state_norm = item.state or "open"
        if state_norm == "opened" then state_norm = "open" end
        local issue = {
            number = item.iid,
            title = item.title,
            url = item.web_url,
            state = state_norm,
            author = author,
            comment_count = item.user_notes_count or 0,
            created_at = item.created_at or "",
            updated_at = item.updated_at or "",
        }
        -- See scm-github/init.lua: empty Lua tables serialize as JSON
        -- `{}`, which fails Rust's Vec<IssueLabel> deserialization.
        -- Omit the key when empty and let serde's default kick in.
        if #labels > 0 then
            issue.labels = labels
        end
        table.insert(issues, issue)
    end
    return issues
end

function M.get_pull_request(args)
    local data = glab({
        "mr", "view", checked_number(args.number),
        "--output", "json",
    })
    local mr = with_merged_at({
        number = data.iid,
        title = data.title,
        state = data.state == "opened" and "open" or data.state,
        url = data.web_url,
        author = data.author.username,
        branch = data.source_branch,
        base = data.target_branch,
        draft = data.draft or false,
    }, data)
    -- What a review workspace needs. `is_fork` is only set when GitLab names
    -- both projects; the host treats a missing one as a fork.
    if type(data.sha) == "string" then
        mr.head_sha = data.sha
    end
    if type(data.source_project_id) == "number"
        and type(data.target_project_id) == "number"
    then
        mr.is_fork = data.source_project_id ~= data.target_project_id
    end
    return mr
end

-- Normalize glab's MR JSON shape to our canonical PullRequest fields.
local function normalize_mr(data)
    return with_merged_at({
        number = data.iid,
        title = data.title,
        state = data.state == "opened" and "open" or data.state,
        url = data.web_url,
        author = (data.author and data.author.username) or "",
        branch = data.source_branch or "",
        base = data.target_branch or "",
        draft = data.draft or false,
    }, data)
end

-- The URL and number of a newly created MR, which glab prints on stdout on a
-- line of its own.
local function created_mr(stdout)
    local url, number
    for line in string.gmatch(stdout or "", "[^\r\n]+") do
        local found, digits = string.match(line, "^%s*(https?://%S+/merge_requests/(%d+))%s*$")
        if found then
            url, number = found, tonumber(digits)
        end
    end
    return url, number
end

-- `glab mr create` has no option for JSON output: it prints the new MR's URL,
-- and the rest is known. `--yes` because it would ask before it submits.
function M.create_pull_request(args)
    if type(args.branch) ~= "string" or args.branch == "" then
        error("create_pull_request needs the workspace branch")
    end
    local glab_args = {
        "mr", "create",
        "--title", args.title,
        "--description", args.body,
        "--source-branch", args.branch,
        "--target-branch", args.base,
        "--yes",
    }
    if args.draft then
        table.insert(glab_args, "--draft")
    end
    local result = host.exec("glab", glab_args)
    local url, number = created_mr(result.stdout)
    -- The URL counts for more than the exit code, as for the GitHub plugin.
    if not url then
        if result.code ~= 0 then
            error("glab failed: " .. result.stderr)
        end
        error("The merge request was created, but glab did not print its URL. "
            .. "Check GitLab before trying again.")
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

function M.merge_pull_request(args)
    local data = glab({
        "mr", "merge", checked_number(args.number),
        "--output-format", "json",
    })
    return normalize_mr(data)
end

-- Normalize GitLab job status to canonical CiCheckStatus values.
-- GitLab returns: created, pending, running, success, failed, canceled,
-- skipped, manual. Map them onto the five canonical CiCheckStatus
-- variants Rust consumes:
--   success                 → "success"
--   failed                  → "failure"
--   canceled                → "cancelled"  (note GitLab's "canceled" — single l)
--   skipped, manual         → "skipped"   (didn't run by design / awaiting manual trigger)
--   created, pending, running → "pending" (in-flight or queued)
-- "manual" is grouped with "skipped" because to the user a job that
-- requires manual triggering and hasn't been triggered behaves
-- identically to a skipped job — it isn't running, it isn't failing,
-- and it carries no signal until someone acts. Without this, both
-- "skipped" and "manual" fell through to "pending" and the UI rendered
-- merged-PR jobs as "Running".
local function normalize_job_status(status)
    local s = string.lower(status or "")
    if s == "success" then return "success" end
    if s == "failed" then return "failure" end
    if s == "canceled" then return "cancelled" end
    if s == "skipped" or s == "manual" then return "skipped" end
    return "pending"
end

function M.ci_status(args)
    local ok, data = pcall(glab, {
        "ci", "status",
        "--branch", args.branch,
        "--output", "json",
    })
    if not ok then
        host.log("warn", "ci_status failed for branch " .. tostring(args.branch) .. ": " .. tostring(data))
        return {}
    end
    local checks = {}
    for _, job in ipairs(data.jobs or {}) do
        table.insert(checks, {
            name = job.name,
            status = normalize_job_status(job.status),
            url = job.web_url,
        })
    end
    return checks
end

local MAX_LOG_CHARS = 4000

function M.ci_failure_logs(args)
    local ok, data = pcall(glab, {
        "ci", "status",
        "--branch", args.branch,
        "--output", "json",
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
    for _, job in ipairs(data.jobs or {}) do
        if string.lower(job.status or "") == "failed"
            and ((not has_wanted) or wanted[job.name])
        then
            local trace = host.exec("glab", {
                "ci", "trace", tostring(job.id),
                "--branch", args.branch,
            })
            if trace.code ~= 0 then
                host.log("warn", "ci_failure_logs failed for GitLab job "
                    .. tostring(job.id) .. ": " .. tostring(trace.stderr or ""))
            else
                local log_text = trace.stdout or ""
                if #log_text > MAX_LOG_CHARS then
                    log_text = string.sub(log_text, -MAX_LOG_CHARS)
                end
                if #log_text > 0 then
                    table.insert(logs, {
                        check_name = job.name,
                        log = log_text,
                        url = job.web_url,
                    })
                end
            end
        end
    end
    return logs
end

return M
