import joblib
from joblib import Parallel, delayed


def run_positives(commands, factory, cfg):
    a = Parallel(n_jobs=2)(delayed(commands[i]()) for i in range(len(commands)))  # xpd: undelayed-parallel-call
    b = Parallel(n_jobs=2)([delayed(factory(cfg)) for _ in commands])  # xpd: undelayed-parallel-call
    runner = joblib.Parallel(n_jobs=2)
    c = runner([joblib.delayed(commands[0]())])  # xpd: undelayed-parallel-call
    with Parallel(n_jobs=2) as parallel:
        d = parallel((delayed(commands[0]()),))  # xpd: undelayed-parallel-call
    return a, b, c, d


def make_tasks(items, work):
    for item in items:
        yield delayed(work)(item)


def run_negatives(commands, factory, cfg, work, items):
    a = Parallel(n_jobs=2)(delayed(commands[i])() for i in range(len(commands)))
    b = Parallel(n_jobs=2)(delayed(factory(cfg))(item) for item in items)
    c = Parallel(n_jobs=2)([(work, (item,), {}) for item in items])
    wrappers = [delayed(factory(cfg)) for _ in items]
    d = Parallel(n_jobs=2)(make_tasks(items, work))
    return a, b, c, wrappers, d
