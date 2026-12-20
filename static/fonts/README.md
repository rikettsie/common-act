# Fonts

Self-hosted so that no page makes a request to a third-party server. Body
text uses the device's own font (`system-ui`); only headings need a web font.

| File | Family | Weight | Licence |
|---|---|---|---|
| `lexend-600.woff2` | Lexend | 600 | SIL OFL 1.1 (`OFL-lexend.txt`) |

Source: the `google/fonts` repository (`ofl/lexend`). An instance of the
variable font at weight 600, subset to Latin (Basic Latin, Latin-1, œ, €,
typographic punctuation) and converted to WOFF2 with fonttools:

    fonttools varLib.instancer "Lexend[wght].ttf" wght=600 -o lexend-600.ttf
    pyftsubset lexend-600.ttf --flavor=woff2 --layout-features='kern,liga,calt' \
      --unicodes="U+0000-00FF,U+0131,U+0152-0153,U+02BB-02BC,U+02C6,U+02DA,U+02DC,U+2000-206F,U+20AC,U+2122,U+2191,U+2193,U+2212,U+2215,U+FEFF,U+FFFD"

The file does not use Lexend's Reserved Font Name (« RevReading Lexend »).
