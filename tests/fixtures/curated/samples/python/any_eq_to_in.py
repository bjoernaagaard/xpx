def known_pet(name: str) -> bool:
    return any(item == name for item in ("cat", "dog", "fox"))  # xpd: any-eq-to-in


def matching_status(record) -> bool:
    return any(record.status == code for code in [200, 201, 204])  # xpd: any-eq-to-in


def within_limit(limit: int, target: int) -> bool:
    return any(idx == target for idx in range(limit))  # xpd: any-eq-to-in


def unchanged_cases(name: str, values: list[object], it, flag: bool) -> tuple[bool, ...]:
    nan_val = float("nan")
    return (
        any(ch == "ab" for ch in "abc"),
        any(item == item.attr for item in ("cat", "dog")),
        any(item == name for item in ("cat", "dog") if flag),
        any(item == next(it) for item in ("cat", "dog")),
        any(item == nan_val for item in [nan_val]),
        any(idx == name for idx in range(10)),
        any(item == name for item in values),
    )
