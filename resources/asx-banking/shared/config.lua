-- Banks and ATMs. Every point was stood on in game. Deposits and company accounts need a bank;
-- ATMs only withdraw and transfer.
ASXBankingConfig = {
    interactDistance = 3.0,
    quickAmounts = { 50, 100, 500, 1000, 5000 },
    historyPage = 20,
    locations = {
        { id = "harbor_central", label = "Harbor Central Bank", kind = "bank", x = -5352.0, y = 3476.0, z = 66.8 },
        { id = "alpha_station_atm", label = "Alpha Gas Station ATM", kind = "atm", x = -5288.0, y = 3503.0, z = 65.6 },
        { id = "harbor_medical_atm", label = "Harbor Medical ATM", kind = "atm", x = -5331.0, y = 3439.0, z = 66.8 },
    },
}
