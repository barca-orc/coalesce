from billing import settings


def test_currency(monkeypatch):
    monkeypatch.setattr(settings, 'CURRENCY', 'eur')
    assert settings.CURRENCY == 'eur'
