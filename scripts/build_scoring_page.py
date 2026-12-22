"""Build site/scoring.html from SCORING.md, so the page and the document never drift apart.

    python scripts/build_scoring_page.py          (from the repo root; needs `pip install mistune`)

The page takes the site's header, sidebar and footer from site/faq.html, and the body is SCORING.md without its title and contents list
(the sidebar does that job). Headings get the same ids GitHub gives them, so links into either copy work the same way.
"""

import re
import sys
from pathlib import Path

import mistune

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "SCORING.md"
TEMPLATE = ROOT / "site" / "faq.html"
OUT = ROOT / "site" / "scoring.html"
REPO = "https://github.com/pinklamb/Krypton/blob/main/"


def slug(text: str) -> str:
    """GitHub's heading anchor: lower case, punctuation dropped, spaces to hyphens."""
    text = re.sub(r"<[^>]+>", "", text).strip().lower()
    return re.sub(r"[^\w\- ]", "", text).replace(" ", "-")


def body_html(markdown_text: str) -> str:
    """SCORING.md as HTML, minus the title and the contents list."""
    markdown_text = markdown_text.split("\n---\n", 1)[1]  # everything after the title, the intro and the contents list
    html = mistune.create_markdown(plugins=["table"], escape=False)(markdown_text)
    html = re.sub(r"<h([23])>(.*?)</h\1>", lambda m: f'<h{m.group(1)} id="{slug(m.group(2))}">{m.group(2)}</h{m.group(1)}>', html)
    html = re.sub(r"<table>(.*?)</table>", r'<div class="scroll"><table>\1</table></div>', html, flags=re.S)
    html = html.replace("<hr />\n", "")
    # links to files in the repository go to GitHub
    return re.sub(r'href="((?:client|site|scripts)/[^"]*)"', lambda m: f'href="{REPO}{m.group(1)}"', html)


def intro_html(markdown_text: str) -> str:
    """The paragraph under the title, as the page's lede."""
    intro = markdown_text.split("\n\n", 2)[1]
    inner = mistune.create_markdown(escape=False)(intro).strip()
    inner = re.sub(r'href="((?:client|site|scripts)/[^"]*)"', lambda m: f'href="{REPO}{m.group(1)}"', inner)
    return inner.replace("<p>", '<p class="lede">', 1)


def page(template: str, markdown_text: str) -> str:
    head, rest = template.split('<main id="content">', 1)
    footer = rest[rest.index("</main>"):]
    head = head.replace("<title>FAQ | Krypton</title>", "<title>How scoring works | Krypton</title>")
    head = re.sub(r'<meta name="description" content="[^"]*">',
                  '<meta name="description" content="Exactly how Krypton scores code: what is counted, how branches are penalized, every limit and weight, '
                  'and how it grew out of radon.">', head)
    head = head.replace(' aria-current="page"', "").replace('<li><a href="scoring">', '<li><a href="scoring" aria-current="page">')
    pager = ('<nav class="pager" aria-label="Previous and next"><a class="prev" href="command-reference"><span><svg class="ar lf" viewBox="0 0 16 16" '
             'aria-hidden="true"><path d="M2.5 8h11M9 3.5 13.5 8 9 12.5"/></svg> Previous</span>Commands</a><a class="next" href="architecture">'
             '<span>Next <svg class="ar" viewBox="0 0 16 16" aria-hidden="true"><path d="M2.5 8h11M9 3.5 13.5 8 9 12.5"/></svg></span>Architecture</a></nav>\n')
    main = ('<main id="content">\n<div class="eyebrow">Reference</div>\n<h1>How Krypton scores code</h1>\n'
            + intro_html(markdown_text) + "\n" + body_html(markdown_text) + "\n" + pager)
    return head + main + footer


def main() -> int:
    OUT.write_text(page(TEMPLATE.read_text(encoding="utf-8"), SOURCE.read_text(encoding="utf-8")), encoding="utf-8", newline="\n")
    print(f"wrote {OUT.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
