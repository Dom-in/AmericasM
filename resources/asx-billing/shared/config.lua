-- Bills. Jobs listed here may send company bills while on duty; the money goes to the company
-- account. Anyone may send a personal bill.
ASXBillingConfig = {
    companyJobs = { police = true, ambulance = true, mechanic = true },
    maxAmount = 1000000,
    dueDays = 7,
    reach = 5.0,
    keepPaidDays = 14,
    listLimit = 40,
}
