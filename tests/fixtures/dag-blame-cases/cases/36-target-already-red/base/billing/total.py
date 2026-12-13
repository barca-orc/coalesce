from billing.rates import TAX


def total(net):
    return net * (1 + TAX)
