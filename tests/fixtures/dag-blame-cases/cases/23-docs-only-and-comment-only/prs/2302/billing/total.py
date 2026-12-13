from billing.rates import TAX


def total(net):
    # Tax is added last.
    return net * (1 + TAX)
