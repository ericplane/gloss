local Log = require(script.Log)
local Types = require(script.Types)

export type Entry = Types.Entry
export type MapOf<K, V> = Types.MapOf<K, V>

local Lib = {}

--- Fires for every entry. Its type is written in `Log.luau`.
Lib.OnEntry = Log.OnEntry

--- Makes an empty map.
function Lib.map(): Types.MapOf<string, number>
	return nil :: any
end

return Lib
