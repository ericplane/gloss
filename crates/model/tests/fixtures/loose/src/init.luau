-- Members the code types `any` on purpose, as a library does to stay under the
-- type solver's limits, with the real types in the docs.

export type Connection = { Disconnect: (self: Connection) -> () }
export type Entry = { name: string, score: number }
export type Store = { name: string }

--[=[
	@within Lib
	@interface Config
	.store Store -- Where data goes.
	.label number -- Shown to users.
	.extra any -- Anything at all.
]=]
export type Config = {
	store: any,
	label: string,
	extra: any,
}

--[=[
	@within Lib
	@type Accessor { Get: () -> number }
	Reads a value.
]=]
export type Accessor = any

--[=[
	@class Lib
	Loosely typed in code, precisely in the docs.
]=]
local Lib = {}

--[=[
	@prop store Store
	@within Lib
	The store.
]=]
Lib.store = nil :: any

--[=[
	@prop total string
	@within Lib
	A code type that does not mention `any` stays.
]=]
Lib.total = 0 :: number

--[=[
	Connects a handler.
	@param handler (value: number) -> () -- Called with each value.
	@return Connection -- Disconnects it.
]=]
function Lib.connect(handler: (...any) -> ()): any
	return nil :: any
end

--[=[
	@param name string
	@return { Entry } -- The top entries.
]=]
function Lib.top(name: string): { any }
	return {}
end

--[=[
	@return number -- How many.
	@return string -- The rest.
]=]
function Lib.pair(): ...any
	return 1, "a"
end

--[=[
	@return (boolean, Entry?)
]=]
function Lib.find(): (boolean, any)
	return false, nil
end

--[=[
	The doc says `any` too: nothing to fill in.
	@param value any
	@return any
]=]
function Lib.echo(value: any): any
	return value
end

--[=[
	The code's types win where they do not mention `any`.
	@param count string
	@return string
]=]
function Lib.size(count: number): number
	return count
end

export type State = "open" | "closed"

--[=[
	Typed `string` in the code to stay under the type solver's limits.
	@param name string
	@return State
]=]
function Lib.state(name: string): string
	return "open"
end

--[=[
	@return "Healthy" | "Outage"
]=]
function Lib.status(): string
	return "Healthy"
end

--[=[
	A doc type that is not literals does not fill in `string`.
	@return Store
]=]
function Lib.label(): string
	return ""
end

return Lib
