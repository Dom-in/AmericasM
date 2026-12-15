-- Staff commands. Group checks and argument parsing come from ASX.RegisterCommand (imports.lua).

ASX.RegisterCommand("setjob", "admin", function(_, args, showError)
    local ok, err = ASXExports.SetJob(args.player.source, args.job, args.grade)
    if not ok then
        return showError(err)
    end
    ASX.Notify(args.player.source, ("Your job is now %s (grade %d)"):format(args.job, args.grade))
end, true, {
    help = "Set a player's job",
    arguments = {
        { name = "player", type = "player", help = "player id" },
        { name = "job", type = "string", help = "job name" },
        { name = "grade", type = "number", help = "grade" },
    },
})

local function moneyCommand(name, fn, verb)
    ASX.RegisterCommand(name, "admin", function(xPlayer, args, showError)
        local ok, res = fn(args.player.source, args.account, args.amount, "staff:" .. (xPlayer and xPlayer.citizenid or "console"))
        if not ok then
            return showError(res)
        end
        ASX.Notify(xPlayer and xPlayer.source or 0, ("%s %s: %s is now %d"):format(verb, args.player.name, args.account, res))
    end, true, {
        help = verb .. " money",
        arguments = {
            { name = "player", type = "player", help = "player id" },
            { name = "account", type = "account", help = "cash, bank or black_money" },
            { name = "amount", type = "number", help = "amount" },
        },
    })
end

moneyCommand("givemoney", ASXMoney.add, "Gave")
moneyCommand("removemoney", ASXMoney.remove, "Took")
moneyCommand("setmoney", ASXMoney.set, "Set")

ASX.RegisterCommand("duty", "user", function(xPlayer, _, showError)
    if xPlayer == nil then
        return showError("load a character first")
    end
    local job = xPlayer.getJob()
    if job.name == ASXConfig.startingJob then
        return showError("you have no job to clock in to")
    end
    local ok, err = ASXExports.SetDuty(xPlayer.source, not job.onduty)
    if not ok then
        return showError(err)
    end
    ASX.Notify(xPlayer.source, job.onduty and "You are now off duty" or "You are now on duty")
end, false, { help = "Toggle duty" })
