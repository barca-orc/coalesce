from billing import settings


def test_currency():
    settings.CURRENCY = 'eur'
    assert settings.CURRENCY == 'eur'
