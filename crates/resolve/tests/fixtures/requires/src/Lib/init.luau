-- An init module: `script` is the Lib folder, so `script.Inner` is a child
-- and `script.Parent` is src.
local Inner = require(script.Inner)
local Self = require("@self/Inner")

return {
	lib = function() end,
	Inner = Inner,
	Self = Self,
}
