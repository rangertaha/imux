"""Sphinx configuration for imux's book: the pages are Markdown (MyST),
the UI tutorial reStructuredText. Built by `make book`, published to
GitHub Pages from main by .github/workflows/pages.yml."""


project = "imux"
author = "Rangertaha"
copyright = "2026, Rangertaha"

extensions = [
    "myst_parser",
    "sphinx_copybutton",
    "sphinx_reredirects",
]

# Pages renamed or merged: their old addresses still land.
redirects = {
    "plugins": "rune-tutorial.html",
    "scripting": "rune.html",
    "extensions": "services.html",
    "nu": "nushell.html#the-nushell-pane",
}
source_suffix = {".rst": "restructuredtext", ".md": "markdown"}
root_doc = "index"
exclude_patterns = [
    "_build",
    "shots",
    "casts/record.py",
    "video/record.py",
    # Each widget's keys, written by make ctm-shots and included in its
    # section; not pages of their own.
    "crates/keys",
]
# Rune is written as Rust here; its `template ${strings}` are not
# Rust's, highlighted as far as they go without a warning.
suppress_warnings = ["misc.highlighting_failure"]

# Markdown: headings linkable as GitHub links them (page.md#a-heading).
# Diagrams are SVGs drawn by docs/diagrams/make.py, never Mermaid.
myst_enable_extensions = ["colon_fence", "deflist", "attrs_inline"]
myst_heading_anchors = 4

# Furo: light and dark as the system is, a menu on a phone, search. The
# brand is the screenshots' teal; the type the system's own (nothing
# fetched), code in a coding font where one is installed.
html_theme = "furo"
html_title = "imux"
FONTS = (
    "system-ui, -apple-system, 'Segoe UI', Roboto, 'Helvetica Neue', "
    "'Noto Sans', 'Liberation Sans', Arial, sans-serif"
)
MONO = (
    "'JetBrains Mono', 'Cascadia Code', 'SF Mono', ui-monospace, Menlo, "
    "Consolas, 'Liberation Mono', monospace"
)
html_theme_options = {
    "sidebar_hide_name": False,
    "navigation_with_keys": True,
    "top_of_page_buttons": ["view"],
    "source_repository": "https://github.com/rangertaha/imux/",
    "source_branch": "main",
    "source_directory": "docs/",
    "light_css_variables": {
        "color-brand-primary": "#1f6f7d",
        "color-brand-content": "#1f6f7d",
        "color-brand-visited": "#1f6f7d",
        "font-stack": FONTS,
        "font-stack--monospace": MONO,
        "font-stack--headings": FONTS,
    },
    "dark_css_variables": {
        "color-brand-primary": "#8cf8f7",
        "color-brand-content": "#8cf8f7",
        "color-brand-visited": "#8cf8f7",
        "color-background-primary": "#14161b",
        "color-background-secondary": "#0f1115",
    },
    "footer_icons": [
        {
            "name": "GitHub",
            "url": "https://github.com/rangertaha/imux",
            "html": '<svg viewBox="0 0 16 16" aria-hidden="true"><path fill="currentColor" d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z"/></svg>',
            "class": "",
        },
    ],
}
pygments_style = "friendly"
pygments_dark_style = "github-dark"
# Copy buttons leave prompts out: `$ imux ls` copies as `imux ls`.
copybutton_prompt_text = r"\$ "
copybutton_prompt_is_regexp = True
copybutton_only_copy_prompt_lines = False
html_static_path = ["_static"]
# The agents video (docs/video/agents.mp4, made by make video) beside the
# agents page that plays it.
html_extra_path = ["fleet-3d.html", "video/agents.mp4"]
# Recordings are animated SVGs (docs/casts/NAME.svg, made by
# docs/casts/record.py and svg.py: make casts), shown as images; the one
# video, real agents recorded with OBS, is the MP4 above.
html_css_files = ["imux.css"]

# make book-links: the release's own downloads are there only once it is
# published, and some sites refuse a program's request.
linkcheck_ignore = [
    r"https://github\.com/rangertaha/imux/releases/download/.*",
    r"https://www\.oreilly\.com/.*",
    r"^[\w-]+\.html$",  # a figure's :target:, a page beside it once built
]
linkcheck_timeout = 20
linkcheck_retries = 2
# crates.io answers a page only to a request that asks for HTML.
linkcheck_request_headers = {"https://crates.io/": {"Accept": "text/html"}}
linkcheck_workers = 4

