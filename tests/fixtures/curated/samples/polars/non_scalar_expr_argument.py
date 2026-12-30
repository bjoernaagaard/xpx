import polars as pl
from polars import col as c

c("x").head(c("n"))  # xpd: polars-non-scalar-expr-argument
pl.col("x").tail(n=c("n"))  # xpd: polars-non-scalar-expr-argument
c("x").limit(c("n").head(1))  # xpd: polars-non-scalar-expr-argument
c("x").top_k(k=c("k"))  # xpd: polars-non-scalar-expr-argument
c("x").bottom_k(c("k"))  # xpd: polars-non-scalar-expr-argument
c("x").slice(
    length=c("n"),  # xpd: polars-non-scalar-expr-argument
    offset=c("start"),  # xpd: polars-non-scalar-expr-argument
)

c("x").head(2)
c("x").head(c("*"))
c("x").slice(0, c("n").first())
frame.group_by("group").agg(c("x").head(c("n").first()))
