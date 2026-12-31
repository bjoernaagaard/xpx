import math
from math import exp


def relative_growth(rate: float) -> float:
    return math.exp(rate) - 1.0  # xpd: exp-minus-one


def decay_alpha(half_life: float) -> float:
    return 1 - math.exp(-math.log(2.0) / half_life)  # xpd: exp-minus-one


def direct_growth(delta: float) -> float:
    return exp(delta) - 1  # xpd: exp-minus-one


def unchanged_cases(rate: float, values: list[float]) -> tuple[float, ...]:
    return (
        math.exp(rate) - 2,
        math.exp(rate) - True,
        math.exp(-2) - 1,
        math.exp(*values) - 1,
        math.log(1 + rate),
    )
