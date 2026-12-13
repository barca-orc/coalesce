from billing.dispatch import handle


def test_refund():
    assert handle('refund', 5) == -5
