--!strict
export type Options = { Start: number, Step: number? }

local Counter = {}

function Counter.add(a: number, b: number): number
	return a + b
end

function Counter.label(options: Options): string
	return `starts at {options.Start}`
end

return Counter
