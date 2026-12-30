import pandas as pd
from pandas import Series as Column

for b in bins:
    count = counts.get(b, pd.Series(0, index=panel.index))  # xpd: eager-series-default-in-loop
    volume = volumes.get(b, default=Column(0.0, index=panel.index))  # xpd: eager-series-default-in-loop
    other = counts.get(b, pd.Series(value, index=panel.index))
