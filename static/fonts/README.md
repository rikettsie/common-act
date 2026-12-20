# Fonts

Self-hosted so that no page makes a request to a third-party server.

| File | Family | Weight | Licence |
|---|---|---|---|
| `atkinson-hyperlegible-400.woff2` | Atkinson Hyperlegible | 400 | SIL OFL 1.1 (`OFL-atkinson-hyperlegible.txt`) |
| `atkinson-hyperlegible-700.woff2` | Atkinson Hyperlegible | 700 | SIL OFL 1.1 (`OFL-atkinson-hyperlegible.txt`) |
| `lexend-600.woff2` | Lexend | 600 | SIL OFL 1.1 (`OFL-lexend.txt`) |

Source: the `google/fonts` repository (`ofl/atkinsonhyperlegible`, `ofl/lexend`).
Lexend is an instance of the variable font at weight 600. All three are
subset to Latin (Basic Latin, Latin-1, œ, €, typographic punctuation) and
converted to WOFF2 with fonttools:

    fonttools varLib.instancer "Lexend[wght].ttf" wght=600 -o lexend-600.ttf
    pyftsubset <font>.ttf --flavor=woff2 --layout-features='kern,liga,calt' \
      --unicodes="U+0000-00FF,U+0131,U+0152-0153,U+02BB-02BC,U+02C6,U+02DA,U+02DC,U+2000-206F,U+20AC,U+2122,U+2191,U+2193,U+2212,U+2215,U+FEFF,U+FFFD"

None of these files uses a Reserved Font Name: Lexend's is « RevReading
Lexend »; Atkinson Hyperlegible declares none.
