import polars as pl
from polars import Series as S

pl.col("payload").list.to_struct(upper_bound=3)  # xpd: polars-list-to-struct-explicit-fields
pl.col("payload").list.to_struct(n_field_strategy="max_width", upper_bound=3)  # xpd: polars-list-to-struct-explicit-fields
S([[1, 2]]).list.to_struct()  # xpd: polars-list-to-struct-explicit-fields
S([[1]]).list.to_struct(fields=lambda i: f"f{i}")  # xpd: polars-list-to-struct-explicit-fields
pl.col("payload").list.to_struct(lambda i: str(i))  # xpd: polars-list-to-struct-explicit-fields
pl.col("x").list.to_struct(["a", "b"])
S([[1]]).list.to_struct(fields=names)
pl.col("x").arr.to_struct()
