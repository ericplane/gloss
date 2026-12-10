--[=[
	@class Account
	A bank account.
]=]
local Account = {}
Account.__index = Account

--[=[
	Makes an account.
	@param owner string -- Who owns it.
]=]
function Account.new(owner: string)
	return setmetatable({ owner = owner, balance = 0 }, Account)
end

--[=[
	Puts money in.
	@yields
	@param amount number -- How much.
]=]
function Account:Deposit(amount: number): ()
end

return Account
