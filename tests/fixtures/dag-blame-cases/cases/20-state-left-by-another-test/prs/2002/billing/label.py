from billing import settings


def label(value):
    return f'{value} {settings.CURRENCY}'


WIDTH = 12
