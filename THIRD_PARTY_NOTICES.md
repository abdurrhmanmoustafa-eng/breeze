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

## Speech recognition

- **Parakeet TDT-CTC 110M** by NVIDIA (`parakeet-tdt_ctc-110m`), converted to
  ONNX and reduced to 8 bit by the sherpa-onnx project. Licence: Creative
  Commons Attribution 4.0, https://creativecommons.org/licenses/by/4.0/ .
  Breeze doesn't contain it: it downloads the unchanged file
  `sherpa-onnx-nemo-parakeet_tdt_ctc_110m-en-36000-int8.tar.bz2` from
  https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models once.
- **sherpa-onnx** (https://github.com/k2-fsa/sherpa-onnx), Apache License 2.0.

The sherpa-onnx library that Breeze is linked with contains:

- ONNX Runtime, MIT License, Copyright (c) Microsoft Corporation. The parts
  inside it (among them Protocol Buffers, Abseil, Eigen, FlatBuffers, RE2 and
  nlohmann/json) are listed with their licences in
  https://github.com/microsoft/onnxruntime/blob/main/ThirdPartyNotices.txt
- kaldi-native-fbank, kaldi-decoder, kaldifst, the Kaldi code they build on,
  and OpenFst, Apache License 2.0
- simple-sentencepiece, Apache License 2.0
- kissfft, BSD 3-Clause License, Copyright (c) 2003-2010 Mark Borgerding
- utf8proc, MIT License, Copyright (c) 2014-2021 Steven G. Johnson, Jiahao
  Chen, Tony Kelman, Jonas Fonseca and other contributors, and 2009, 2013
  Public Software Group e. V., Berlin, Germany

The text of the MIT License is the one at the end of this file, with the
holders named above. The Apache License 2.0 is in `THIRD_PARTY_LICENSES.txt`.
The BSD 3-Clause License says:

> Redistribution and use in source and binary forms, with or without
> modification, are permitted provided that the following conditions are met:
>
> 1. Redistributions of source code must retain the above copyright notice,
>    this list of conditions and the following disclaimer.
> 2. Redistributions in binary form must reproduce the above copyright notice,
>    this list of conditions and the following disclaimer in the documentation
>    and/or other materials provided with the distribution.
> 3. Neither the name of the copyright holder nor the names of its
>    contributors may be used to endorse or promote products derived from this
>    software without specific prior written permission.
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
> AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
> IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
> ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE
> LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
> CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
> SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
> INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
> CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
> ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
> POSSIBILITY OF SUCH DAMAGE.

## Not affiliated

Breeze is an independent project. It is not made, endorsed or supported by
OpenAI, Anthropic, NVIDIA or the Freefall contributors, and it contains none of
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
