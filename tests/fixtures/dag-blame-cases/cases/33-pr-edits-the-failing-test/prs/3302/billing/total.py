from billing.rates import TAX


def total(net):
    return net * (1 + TAX)


MAX_NET = 10_000
