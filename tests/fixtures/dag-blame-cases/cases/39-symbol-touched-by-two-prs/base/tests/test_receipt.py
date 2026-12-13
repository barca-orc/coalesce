from billing.receipt import receipt


def test_receipt():
    assert receipt(1.25) == 1.2
