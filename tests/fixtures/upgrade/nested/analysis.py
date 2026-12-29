import pandas as pd

pd.DataFrame({"a": [1]}).assign(b=lambda d: d["a"] * 2)
