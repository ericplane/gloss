local Account = require(script.Account)
local Ledger = require(script.Ledger)

--[=[
	@class Bank
	@server
	The bank.
]=]
local Bank = {}

--[=[
	The account class.
]=]
Bank.Account = Account

Bank.Ledger = Ledger

--[=[
	Opens the vault.
	@param code string -- The code.
]=]
function Bank.open(code: string): boolean
	return true
end

--[=[
	@class Vault
	@client
	A class with nothing in code.
]=]

--[=[
	@within Vault
	@method Unlock
	Unlocks it.
	@param code string
	@return boolean
]=]

--[=[
	@within Vault
	@prop Size number
	How big.
]=]

--[=[
	@class Token
	A token, typed in code.
]=]
export type Token = {
	--- How much it is worth.
	value: number,
	Spend: (self: Token, amount: number) -> boolean,
}

function Bank.mint(): Token
	return nil :: any
end

--[=[
	@class Ledger
	Records entries.
]=]

return Bank
