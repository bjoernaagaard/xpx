import pyarrow.compute as pc
import pyarrow.parquet as pq
from pyarrow.parquet import filters_to_expression as pred

path = "data.parquet"

pq.read_table(path, filters=[("x", "=", None)])  # xpd: parquet-null-comparison-filter
pq.ParquetDataset(path, filters=[[("x", "!=", None)], [("id", "=", 13)]])  # xpd: parquet-null-comparison-filter
pred([("x", "==", None), ("y", "!=", None)])  # xpd: parquet-null-comparison-filter, parquet-null-comparison-filter
pred(filters=[("x", "=", None)])  # xpd: parquet-null-comparison-filter

# Clean usage
pq.read_table(path, filters=pc.field("x").is_null())
pq.read_table(path, filters=pc.field("x").is_valid())
pq.read_table(path, filters=[("x", "in", [None])])
pred([("x", "not in", [None])])
pred([("x", "=", "None")])
pred([("x", "=", 1)])
