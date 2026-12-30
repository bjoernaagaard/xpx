import polars as pl
from polars import Series as S

pl.Series([1, 2, 2, 3]).search_sorted([2, 4], side="right")  # xpd: polars-search-sorted-list-target
pl.col("x").search_sorted(element=[2, 4])  # xpd: polars-search-sorted-list-target
s = S([1])
s.search_sorted([])  # xpd: polars-search-sorted-list-target
s.search_sorted(pl.Series([2, 4]))
pl.col("lists").search_sorted(pl.lit([0, 2]))
