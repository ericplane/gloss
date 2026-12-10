--- One log entry.
export type Entry = {
	message: string,
}

type function Shaped(K, V)
	return K
end

--- A map, shaped by a type function.
export type MapOf<K, V> = Shaped<K, V>

return nil
