from app.settings import RETRIES


def attempts():
    return RETRIES + 1
