-- Review router: an example decision plugin.
--
-- Claudette calls `M.agents(args)` with
--   args.files  list of { path, status, previous_path, lines_added, lines_removed }
--               status is "added", "modified", "deleted" or "renamed";
--               previous_path is nil unless renamed; lines_added and lines_removed are
--               nil when the file has no lines to count: binary content, a line of
--               over 4,096 bytes (minified and many generated files), lone carriage
--               returns, a submodule, or a file that git stores in another form
--               (LFS, another encoding). It can hold any amount of code, so never
--               read nil as zero. A count is a hint about size and no proof that a
--               change is harmless
--   args.task   { title, description }
-- and expects { use = { "bot-handle", ... }, reason = "..." }.
--
-- A decision plugin can only decide. `host` has json_decode, json_encode,
-- config and log, and there are no random numbers or clock.

local M = {}

local DOC_EXTENSIONS = { md = true, mdx = true, txt = true, rst = true, adoc = true }

-- Whole words in a path that mark sensitive code.
local RISKY_WORDS = {
  auth = true, authentication = true, authorization = true, oauth = true,
  login = true, password = true, passwords = true, session = true, sessions = true,
  secret = true, secrets = true, token = true, tokens = true,
  credential = true, credentials = true, crypto = true, encryption = true,
  permission = true, permissions = true, sandbox = true, security = true,
  migration = true, migrations = true, payment = true, payments = true, billing = true,
  workflows = true, deploy = true,
}

local function is_doc(path)
  local extension = path:match("%.(%w+)$")
  return extension ~= nil and DOC_EXTENSIONS[extension:lower()] == true
end

local function risky_word(path)
  -- Split camelCase, so "authToken.ts" reads as "auth Token ts".
  local spaced = path:gsub("(%l)(%u)", "%1 %2")
  for word in spaced:gmatch("%a+") do
    if RISKY_WORDS[word:lower()] then
      return word:lower()
    end
  end
  return nil
end

-- A reason may have 2,000 bytes, and a path can be longer than that. Keeps the
-- end, which has the file's name, and begins at a whole UTF-8 character.
local MAX_SHOWN = 400

local function shown(path)
  if #path <= MAX_SHOWN then
    return path
  end
  local first = #path - MAX_SHOWN + 1
  while first <= #path and bit32.band(path:byte(first), 0xC0) == 0x80 do
    first += 1
  end
  return "…" .. path:sub(first)
end

-- A rename counts for both of its paths.
local function paths_of(file)
  return { file.path, file.previous_path }
end

local function bots(key)
  local handles = {}
  for _, part in ipairs((host.config(key) or ""):split(",")) do
    local handle = part:match("^%s*@?(.-)%s*$")
    if handle ~= "" then
      table.insert(handles, handle)
    end
  end
  return handles
end

function M.agents(args)
  if #args.files == 0 then
    error("there are no changed files to choose reviewers for")
  end

  local docs_only = true
  local lines = 0
  local risk = nil
  local uncounted = nil
  for _, file in ipairs(args.files) do
    if file.lines_added and file.lines_removed then
      lines += file.lines_added + file.lines_removed
    else
      uncounted = uncounted or file.path
    end
    for _, path in ipairs(paths_of(file)) do
      if not is_doc(path) then
        docs_only = false
        local word = risky_word(path)
        if word and not risk then
          risk = `{shown(file.path)} touches sensitive code ({word})`
        end
      end
    end
  end

  -- Also for a document: its name says nothing about what is in it.
  if uncounted then
    risk = risk or `the lines of {shown(uncounted)} cannot be counted`
  elseif docs_only then
    return { use = bots("docs_bots"), reason = "Only documentation changed." }
  end

  if not risk and lines >= (host.config("risky_lines") or 500) then
    risk = `the change is large ({lines} lines)`
  end
  if risk then
    return { use = bots("risky_bots"), reason = `Risky change: {risk}.` }
  end

  return { use = bots("ordinary_bots"), reason = "Ordinary code change." }
end

return M
