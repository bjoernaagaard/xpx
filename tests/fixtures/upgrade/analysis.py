import pandas as pd
import numpy as np
from arch import arch_model

df = pd.DataFrame({"a": [1]})
pd.Timestamp.utcnow()
df.assign(b=lambda d: d["a"] * 2)
df.assign(c=lambda d: -d["a"])
df.assign(d=lambda d: d["a"] ** 2)
unknown.assign(e=lambda d: d["a"] * 2)
df["a"].apply(pd.Series)
np.trapz(y)
np.AxisError
np.char.slice(x, 1, 3)
np.char.upper(x)  # xpx: ignore[numpy/char-module]
arch_model(y).forecast(reindex=False)
arch_model(y).forecast(reindex=False, **kwargs)
