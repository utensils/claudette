-- Runs once in every decision VM before the plugin, see `decision.rs`.
-- It replaces the few library functions that would let a plugin see a memory
-- address or stay inside one C call past the deadline. The originals are only
-- reachable as upvalues here, and the VM has no `debug` library to get at them.

local describe, MAX_SEARCH = ...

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

-- Sorting without a comparator never leaves C. A Luau comparator does.
local raw_sort = table.sort
local function ascending(a, b)
  return a < b
end
function table.sort(list, compare)
  return raw_sort(list, if compare == nil then ascending else compare)
end
