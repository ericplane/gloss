local Inner = require(script.Parent.Inner)

--- A point.
export type Point = {
	x: number,
	y: number,
}
export type Alias = Inner.Alias
export type Shape = {
	known: () -> (),
	--- Not in the code.
	extra: (n: number) -> string,
}
export type Result = {
	ok: boolean,
	value: Inner.Alias,
}
type ObjFields = {
	--- Reads it.
	value: (self: any) -> number,
	size: number,
}
export type Obj = typeof(setmetatable({} :: ObjFields, {} :: { __index: any }))

return nil
