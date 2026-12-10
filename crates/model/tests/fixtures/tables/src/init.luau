local Lib = {}

--[=[
	The colors.
]=]
Lib.Colors = table.freeze({
	--- Bright red.
	Red = 1,
	Blue = 2,
	Green = 3,
})

--[=[
	@within Lib
	@prop Colors.Blue number
	Deep blue.
]=]

--[=[
	The tools.
]=]
Lib.Tools = require(script.Tools)

--[=[
	Builds through the alias.
	See [Lib.Tools.build], [Tools.build()], [Tools:build] and [Lib.Colors.Red].
]=]
function Lib.make(): () end

Lib.A = {}
Lib.A.Util = {}
function Lib.A.Util.one(): () end

Lib.B = {}
Lib.B.Util = {}
function Lib.B.Util.two(): () end

return Lib
