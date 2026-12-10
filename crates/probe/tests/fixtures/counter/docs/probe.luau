-- The probe fixture: a concrete counter for the probes to reach members through.
local ReplicatedStorage = game:GetService("ReplicatedStorage")
local Counter = require(ReplicatedStorage.Packages.Counter)

return { counter = Counter.new(1) }
