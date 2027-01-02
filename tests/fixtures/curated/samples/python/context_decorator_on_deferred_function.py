from contextlib import contextmanager
from decimal import Decimal, localcontext


@contextmanager
def high_precision():
    with localcontext() as context:
        context.prec = 50
        yield


@high_precision()  # xpd: context-decorator-on-deferred-function
async def exchange_rate(fetch_price):
    price = await fetch_price()
    return Decimal(1) / price


@high_precision()  # xpd: context-decorator-on-deferred-function
def reciprocals(prices):
    for price in prices:
        yield Decimal(1) / price


async def precise_exchange_rate(fetch_price):
    with high_precision():
        price = await fetch_price()
        return Decimal(1) / price


def precise_reciprocals(prices):
    with high_precision():
        for price in prices:
            yield Decimal(1) / price
