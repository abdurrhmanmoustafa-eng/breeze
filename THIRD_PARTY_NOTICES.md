# Third-party notices

## Freefall

`vendor/freefall/` contains crates from the Freefall project (commit
`88520b21c6afdb85ad616d3486ca6cf988a40eeb`), used under the MIT License. The
full licence text is in `vendor/freefall/LICENSE` and at the end of this file.

What Breeze uses: the input backend, user-input monitor, UI Automation reader,
window list, the command-line grammar and the safety rules.

What was changed: the `freefall-windows` command-line program and the crates'
test folders were left out. In the library code one file was changed:
`windows/src/win/ax.rs` can also read controls that a helper process draws
inside an app's window, such as web pages. The rest is unmodified.

These Breeze files are adapted from Freefall code and carry the same notice:

- `crates/core/src/eyes.rs` (from `clients/windows/src/win/capture.rs`)
- `crates/core/src/prompt.rs` (from `src/freefall/brain/prompt.py`)
- `crates/core/src/instant.rs` (idea and phrases from `src/freefall/instant.py`)

> MIT License. Copyright (c) 2026 Freefall contributors

## Not affiliated

Breeze is an independent project. It is not made, endorsed or supported by
OpenAI, Anthropic or the Freefall contributors, and it contains none of
OpenAI's code or artwork.

## The Freefall licence

MIT License

Copyright (c) 2026 Freefall contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
