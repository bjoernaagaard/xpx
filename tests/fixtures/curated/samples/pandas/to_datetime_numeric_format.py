import pandas as pd
from pandas import to_datetime as parse

pd.to_datetime([20261230], format="%Y%m%d")  # xpd: to-datetime-numeric-format
parse(arg=20261230, format="%Y%m%d")  # xpd: to-datetime-numeric-format
parse((20261230, 20261231), format="%Y%m%d")  # xpd: to-datetime-numeric-format
pd.to_datetime(["20261230"], format="%Y%m%d")
pd.to_datetime(1, unit="s")
