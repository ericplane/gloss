--[=[
	@class
]=]

--[=[
	@within
	@function
]=]

--[=[
	@type
]=]

--[=[
	@within Lib
	@method Lib:weird.name
	[unclosed link and `[code]` and [Lib.ok]()
]=]

--- [Lib.ok
local Lib = {}

--- Works.
function Lib.ok(): () end

function Lib.broken(
	-- never closed

return Lib
