import io


def render_pages(blocks: list[str]) -> list[str]:
    pages: list[str] = []
    buffer = io.StringIO()
    for block in blocks:
        buffer.truncate(0)  # xpd: memory-stream-truncate-without-seek
        buffer.write(block)
        pages.append(buffer.getvalue())
    return pages
