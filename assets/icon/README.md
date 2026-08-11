# App icon

The television emoji (U+1F4FA) from [Noto Emoji](https://github.com/googlefonts/noto-emoji)
(Apache License 2.0, text in `LICENSE` alongside), vendored as `whatson.svg`
with pre-rendered PNGs and a
Windows `.ico`. Regenerate with:

    rsvg-convert -w 256 -h 256 whatson.svg -o whatson-256.png   # …and 128/48
    magick whatson-256.png whatson-128.png whatson-48.png whatson.ico
