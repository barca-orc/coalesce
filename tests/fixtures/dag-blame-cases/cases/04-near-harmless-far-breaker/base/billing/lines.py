from billing.prices import price


def line(code):
    return 'due ' + price(code)
