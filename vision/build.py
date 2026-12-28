"""Bundle the feature checklist into a single offline HTML file."""
import base64
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent


def embedded(mime, contents):
    return f"data:{mime};base64," + base64.b64encode(contents).decode("ascii")


def portable():
    page = (HERE / "index.html").read_text(encoding="utf-8")
    style = (HERE / "style.css").read_text(encoding="utf-8")
    cup = embedded("image/svg+xml", (ROOT / "assets/icon.svg").read_bytes())
    page = page.replace("../assets/icon.svg", cup)
    for name in ("geist", "fraunces"):
        path = f"../website/fonts/{name}.woff2"
        style = style.replace(path, embedded("font/woff2", (HERE / path).read_bytes()))
    for source, mime, contents in [
        ("style.css", "text/css", style.encode()),
        ("features.js", "text/javascript", (HERE / "features.js").read_bytes()),
        ("goals.js", "text/javascript", (HERE / "goals.js").read_bytes()),
    ]:
        assert page.count(f'"{source}"') == 1
        page = page.replace(f'"{source}"', '"' + embedded(mime, contents) + '"')
    target = ROOT / "target" / "CozyCode-Vision.html"
    target.parent.mkdir(exist_ok=True)
    target.write_text(page, encoding="utf-8")
    print(target)


if __name__ == "__main__":
    portable()
