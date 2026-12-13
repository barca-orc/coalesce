from billing.settings import flag


def total(net):
    return net + 2 if flag('NEW_FEES') else net + 1


MAX_NET = 10_000
