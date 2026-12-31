import math


def is_square(n: int) -> bool:
    floor_root = int(math.sqrt(n))  # xpd: int-math-sqrt
    return floor_root * floor_root == n


def trial_divisors(n):
    root = math.sqrt(n)
    return range(3, int(root) + 1, 2)  # xpd: int-math-sqrt


def radius_limit(radius: float) -> range:
    return range(int(math.sqrt(radius)))
