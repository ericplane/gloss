--[=[
	@class Signal
	Fires handlers.
]=]
local Signal = {}
Signal.__index = Signal

function Signal.new()
	return setmetatable({}, Signal)
end

--[=[
	@within Signal
	@method Connect
	Connects a handler.

	@param handler (...any) -> () -- Called on fire.
	@return Connection -- The connection.
]=]
-- Connects a function.
function Signal.Connect(self: any, fn: (...any) -> ()): any
	return nil
end

--[=[
	@within Signal
	@method DisconnectAll
	Disconnects everything.
]=]
function Signal.DisconnectAll(self: any): ()
end

--[=[
	@within Signal
	@method Destroy
	The same function as DisconnectAll.
]=]
-- Disconnects handlers.
Signal.Destroy = Signal.DisconnectAll

type Impl = { handlers: { (...any) -> () } }

--[=[
	@within Signal
	@method Merge
	Merges another signal's handlers into this one.
]=]
function Signal.Merge(self: Impl, other: Impl?): { Impl }
	return { self }
end

return Signal
