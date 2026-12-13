from billing.lines import line


def invoice(code):
    return line(code) + '.'
