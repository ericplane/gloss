--[=[
	@class Basic

	A tiny library for tests. See [Basic.Greet] and [Basic.Missing].
]=]
local Basic = {}

--- Says hello.
--- @param who string -- Who to greet.
function Basic.Greet(name: string): string
	return "hello " .. name
end

function Basic.Undocumented(x: number): number
	return x
end

--- Adds two numbers.
--- @return string
function Basic.Add(a: number, b: number): number
	return a + b
end

export type Options = { Verbose: boolean }

return Basic
