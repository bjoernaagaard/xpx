from sklearn.model_selection import TimeSeriesSplit as Rolling, cross_val_predict as oof

oof(m, X, y, cv=Rolling(n_splits=3, gap=1))  # xpd: cross-val-predict-time-series-split
oof(m, X, y, cv=Rolling(3).split(X))  # xpd: cross-val-predict-time-series-split
