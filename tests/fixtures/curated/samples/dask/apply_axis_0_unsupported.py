import dask.dataframe as dd
import pandas as pd

frame = dd.from_pandas(pd.DataFrame({"a": [1, 2]}), npartitions=1)
totals = frame.apply(lambda col: col.sum(), axis=0)  # xpd: apply-axis-0-unsupported
frame.sum()
frame.apply(lambda row: row.sum(), axis=1)
frame["a"].apply(abs)

records = dd.read_csv("data.csv")
features = records.dtypes[records.dtypes != "object"].index
records[features] = records[features].apply(lambda col: col.mean())  # xpd: apply-axis-0-unsupported
records[["a"]].apply(sum, axis="index")  # xpd: apply-axis-0-unsupported
