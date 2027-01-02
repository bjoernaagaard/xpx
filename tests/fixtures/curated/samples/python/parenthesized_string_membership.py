def is_index(kind: str) -> bool:
    return kind in ("string")  # xpd: parenthesized-string-membership


def is_inequality_constraint(constraint: dict[str, str]) -> bool:
    return constraint["type"] in ("ineq")  # xpd: parenthesized-string-membership


def excludes_legacy_mode(mode: str) -> bool:
    return mode not in ("legacy")  # xpd: parenthesized-string-membership


def valid_membership_controls(kind: str, byte_val: int, suffix: str) -> tuple[bool, ...]:
    multiline = kind in ("""first
second""")
    wrapped = kind in (
        "string"
    )
    return (
        kind == "string",
        kind in ("string",),
        kind in ("string", "object"),
        kind in "abc",
        byte_val in (b"abc"),
        kind in (f"str_{suffix}"),
        kind in (""),
        kind in ("a"),
        "a" in ("abc"),
        kind in ("foo" "bar"),
        multiline,
        wrapped,
        bool(kind in "abc"),
        (kind in "abc"),
    )
