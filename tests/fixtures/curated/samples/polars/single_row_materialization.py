import polars as pl
from polars import DataFrame as Frame

frame = pl.read_parquet(path)
frame.to_dicts()[0]["x"]  # xpd: single-row-materialization
Frame({"x": [1]}).rows()[-1]  # xpd: single-row-materialization
frame.rows(named=True)[+2]  # xpd: single-row-materialization
frame.rows(named=False)[1]  # xpd: single-row-materialization
frame.rows()[index]
frame.to_dicts()[:10]
