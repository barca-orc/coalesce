from shop.refunds import refund


def test_refund():
    assert refund({'total': 12}) == -12
