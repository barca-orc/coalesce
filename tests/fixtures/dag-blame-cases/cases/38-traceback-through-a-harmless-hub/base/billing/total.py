from billing.rates import fee
from utils.checks import positive


def total(net):
    return positive(net + fee())
