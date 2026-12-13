from billing.currency import symbol


def amount(code):
    return symbol(code) + '5'
