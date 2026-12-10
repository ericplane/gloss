export type Signal<T...> = {
	Fire: (self: Signal<T...>, T...) -> (),
}

local Signal = {}

function Signal.new(): any
	return nil
end

return Signal
