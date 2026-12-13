from importlib import import_module


def handle(kind, value):
    return import_module(f'handlers.{kind}').run(value)


KINDS = ('charge', 'refund')
