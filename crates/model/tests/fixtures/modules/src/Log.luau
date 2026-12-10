local Signal = require(script.Parent.Signal)
local Types = require(script.Parent.Types)

local Log = {}

Log.OnEntry = Signal.new() :: Signal.Signal<Types.Entry>

return Log
