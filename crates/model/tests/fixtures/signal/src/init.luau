local Signal = require(script.Signal)

--[=[
	@class Connection
	A link between a signal and a handler.
]=]
export type Connection = {
	Connected: boolean,
	Disconnect: (self: Connection) -> (),
}

export type Signal = {
	Connect: (self: Signal, handler: (...any) -> ()) -> Connection,
	Fire: (self: Signal, ...any) -> (),
}

--[=[
	@class Lib
	Signals.
]=]
local Lib = {}

function Lib.signal(): Signal
	return Signal.new() :: any
end

setmetatable(Lib, {
	--[=[
		Starts a count.
		@param start number -- Where to begin.
	]=]
	__call = function(_self, start: number): number
		return start
	end,
})

return Lib
