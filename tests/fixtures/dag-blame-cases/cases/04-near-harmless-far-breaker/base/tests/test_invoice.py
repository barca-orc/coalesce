from billing.invoice import invoice


def test_invoice():
    assert invoice('eur') == 'due E5.'
