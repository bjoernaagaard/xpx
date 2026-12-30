from sklearn.preprocessing import TargetEncoder as TE

train = TE().fit(X, y).transform(X)  # xpd: target-encoder-fit-then-transform
encoded = TE(smooth=0).fit(X=keys, y=target).transform(X=keys)  # xpd: target-encoder-fit-then-transform
test = TE().fit(X_train, y_train).transform(X_test)
