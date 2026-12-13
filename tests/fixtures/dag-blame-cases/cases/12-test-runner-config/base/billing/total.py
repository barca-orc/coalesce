import warnings


def total(net):
    warnings.warn('total() moves next year', DeprecationWarning)
    return net + 1
