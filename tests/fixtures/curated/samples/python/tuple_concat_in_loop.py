def collect_labels(values):
    labels: tuple[str, ...] = ()
    for value in values:
        if not value:
            raise ValueError("empty label")
        labels += (str(value),)  # xpd: tuple-concat-in-loop
    return labels
