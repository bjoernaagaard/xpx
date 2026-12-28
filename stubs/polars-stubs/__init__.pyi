from typing import Any

from polars.dataframe.frame import DataFrame
from polars.expr.expr import Expr
from polars.lazyframe.frame import LazyFrame

__all__ = ["DataFrame", "Expr", "LazyFrame", "col", "read_parquet", "scan_parquet"]

def col(*names: Any) -> Expr: ...
def read_parquet(source: Any, *args: Any, **kwargs: Any) -> DataFrame: ...
def scan_parquet(source: Any, *args: Any, **kwargs: Any) -> LazyFrame: ...
