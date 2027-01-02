import xml.etree.ElementTree as ET


def find_tag(text: str) -> str:
    root = ET.fromstring(text)
    node = root.find("a")
    if node:  # xpd: elementtree-truth-value
        return "found"
    if not root.find("b"):  # xpd: elementtree-truth-value
        return "missing"
    chosen = root.find("c") or root  # xpd: elementtree-truth-value
    return chosen.tag


def explicit_tests(root: ET.Element) -> str:
    node = root.find("a")
    if node is not None and len(node):
        return node.tag
    first = root.find("c")
    chosen = first if first is not None else root
    return chosen.tag
