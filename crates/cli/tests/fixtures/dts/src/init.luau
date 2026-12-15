--[=[
	@class Shop

	Sells items to players.
]=]
local Shop = {}

--- Buys an item for a player.
function Shop.Buy(player: Player, item: string): boolean
	return true
end

--- Refunds an item.
function Shop.Refund(player: Player, item: string): boolean
	return false
end

--- The shop's version.
Shop.Version = "1.0.0"

--[=[
	@within Shop
	@interface Receipt
	.Item string -- The item bought.
	.Price number -- What it cost.

	A finished purchase.
]=]
export type Receipt = { Item: string, Price: number }

return Shop
