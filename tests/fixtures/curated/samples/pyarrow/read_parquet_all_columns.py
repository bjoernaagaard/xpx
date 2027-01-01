import pyarrow.parquet as pq
from pyarrow.parquet import read_table as read

path = "data.parquet"

pq.read_table(path).select(["id", "value"])  # xpd: read-parquet-all-columns
read(source=path).select(("value", "id"))  # xpd: read-parquet-all-columns

# Clean usage
pq.read_table(path, columns=["id", "value"])
pq.read_table(path, columns=["id"]).select(["id"])
pq.read_table(path, filters=terms).select(["id"])
pq.read_table(path, **opts).select(["id"])
pq.read_table(path).select(["s.x"])
pq.read_table(path).select(["id", "id"])
pq.read_table(path).select([0])
pq.read_table(path).select([])
pq.read_table(path).select(names)
pq.read_table(path).select(["id", *more])
table = pq.read_table(path)
table.select(["id"])
other.read_table(path).select(["id"])
