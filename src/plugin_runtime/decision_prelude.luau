-- Runs once in every decision VM before the plugin, see `decision.rs`.
-- It replaces library functions so that a plugin cannot see a memory address or
-- stay inside C past the deadline. The originals are only reachable as upvalues
-- here, and the VM has no `debug` library to get at them.

local globals, describe, MAX_SEARCH = ...

local type, error, select = type, error, select
local raw_tostring, pack, unpack = tostring, table.pack, table.unpack
local PLAIN = { ["nil"] = true, boolean = true, number = true, string = true, vector = true }

-- `tostring({})` is an address, different on every run. Print the type name.
local function to_text(value)
  local kind = type(value)
  if PLAIN[kind] then
    return raw_tostring(value)
  end
  local handler, text = describe(value)
  if handler ~= nil then
    text = handler(value)
    if type(text) ~= "string" then
      error("'__tostring' must return a string")
    end
  end
  return text or kind
end

function tostring(...)
  if select("#", ...) == 0 then
    error("missing argument #1 to 'tostring'")
  end
  return (to_text((...)))
end

-- `%s`, `%*` and `{interpolation}` all end up here.
local raw_format = string.format
function string.format(format, ...)
  local args = pack(...)
  for i = 1, args.n do
    if not PLAIN[type(args[i])] then
      args[i] = to_text(args[i])
    end
  end
  return raw_format(format, unpack(args, 1, args.n))
end

-- The interrupt does not run while C compares bytes, and the worst case is the
-- product of the two lengths.
for _, name in { "find", "match", "gmatch", "gsub", "split" } do
  local raw = string[name]
  string[name] = function(subject, pattern, ...)
    if type(subject) == "string" and type(pattern) == "string" and #subject * #pattern > MAX_SEARCH then
      error("string." .. name .. ": the text and pattern are too large")
    end
    if pattern == nil then
      return raw(subject)
    end
    return raw(subject, pattern, ...)
  end
end

-- A sort without a comparator never leaves C, and the interrupt runs when Luau
-- code is called, never when C calls C. So always compare in Luau.
local raw_sort = table.sort
local function ascending(a, b)
  return a < b
end
function table.sort(list, compare)
  if compare == nil then
    return raw_sort(list, ascending)
  elseif type(compare) ~= "function" then
    return raw_sort(list, compare) -- raises the usual type error
  end
  return raw_sort(list, function(a, b)
    return compare(a, b)
  end)
end

-- Errors point at the caller of `error`, not at this file.
local raw_error = error
globals.error = function(message, level)
  level = if level == nil then 1 else level
  raw_error(message, if type(level) == "number" and level > 0 then level + 1 else level)
end

-- The same holds for everything else in C that calls a function: `__eq` in
-- `table.find`, a replacement in `gsub`, and metamethods of plain operators.
-- With no C function in the plugin's hands, each such call enters Luau.
local function in_luau(raw)
  return function(...)
    return raw(...)
  end
end

-- That includes the iterators these return.
local function with_luau_iterator(raw, sample)
  local advance = in_luau((raw(sample)))
  return function(...)
    local _, state, start = raw(...)
    return advance, state, start
  end
end
globals.pairs = with_luau_iterator(pairs, {})
globals.ipairs = with_luau_iterator(ipairs, {})
utf8.codes = with_luau_iterator(utf8.codes, "")

local guarded_gmatch = string.gmatch
function string.gmatch(...)
  return in_luau(guarded_gmatch(...))
end

for name, value in globals do
  if type(value) == "table" then
    for key, item in value do
      if type(item) == "function" then
        value[key] = in_luau(item)
      end
    end
  elseif type(value) == "function" and name ~= "error" then
    globals[name] = in_luau(value)
  end
end

-- Strings share one metatable. Methods still work through its `__index`.
table.freeze(getmetatable(""))
