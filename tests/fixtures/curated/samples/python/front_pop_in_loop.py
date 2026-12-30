def visit(start):
    queue: list[tuple[int, int]] = [(start, 0)]
    while queue:
        node, depth = queue.pop(0)  # xpd: front-pop-in-loop
        visit_one(node, depth)
