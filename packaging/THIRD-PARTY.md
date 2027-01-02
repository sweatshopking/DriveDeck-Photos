# Third-party software

## Rust libraries

DriveDeck Photos is built from the Rust crates listed in `Cargo.lock`, under their own licenses, all compatible with
the GPL-3.0. Slint is used under its GPL-3.0 option. The thumbnail code comes from Fotema (GPL-3.0-or-later).

The list of certificate authorities the web trusts comes from Mozilla, through the crate `webpki-roots`. It's data under the
Community Data License Agreement - Permissive, version 2.0: https://cdla.dev/permissive-2-0/

## Libraries that come along on Windows

The folder `lib` has libheif, LibRaw and mpv's library with FFmpeg in it, each under its own licence, all compatible with the GPL-3.0. They're built
from source by `packaging/windows-libs/build.sh`. `lib/BUNDLED-LIBRARIES.txt` says what exactly is in them and where it's from, the folder
`licences` has their licences and those of the Rust libraries, and the exact sources are beside each release, in `windows-libs-sources.tar`. On Linux, Photos
uses the system's.

None of them can decode HEVC. HEIC photos and HEVC videos are handed to the decoder that Windows has, or that's sold in Microsoft's Store as
HEVC Video Extensions; that one isn't part of Photos.

Portions of this software are copyright © 1996-2026 The FreeType Project (https://freetype.org). All rights reserved.

This software is based in part on the work of the Independent JPEG Group (through FFmpeg).

The installer is made with NSIS (zlib licence).

## In the app

- Maps: Natural Earth (public domain).
- Places: GeoNames (CC BY 4.0, https://www.geonames.org).
- `data/strangers.ddp`, which tells faces and pets apart better: averages over groups of photos from FairFace (CC BY 4.0,
  Kimmo Kärkkäinen and Jungseock Joo, https://github.com/joojs/fairface), Open Images (photos CC BY 2.0,
  https://storage.googleapis.com/openimages/web/index.html), and COCO (https://cocodataset.org). No single photo or face is
  in it.
- `data/lenses.ddp`, which says how lenses bend, darken, and fringe a picture: from Lensfun's database
  (https://github.com/lensfun/lensfun, by its contributors), put into a smaller form by `tools/lenses.py`. Its license is
  CC BY-SA 3.0 (https://creativecommons.org/licenses/by-sa/3.0/), and that holds for this file, too.
- `assets/models/sky.onnx`, which finds the sky in a photo: from Sky-Segmentation-and-Post-processing
  (https://github.com/xiongzhu666/Sky-Segmentation-and-Post-processing), made into ONNX. Its license, MIT:

  > Copyright (c) 2021 xiongzhu666
  >
  > Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
  > documentation files (the "Software"), to deal in the Software without restriction, including without limitation the
  > rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit
  > persons to whom the Software is furnished to do so, subject to the following conditions:
  >
  > The above copyright notice and this permission notice shall be included in all copies or substantial portions of the
  > Software.
  >
  > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE
  > WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR
  > COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
  > OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.
- Developing RAW photos (`highlights.rs`, `noise.rs`, `balance.rs`, `curve.rs`, `tone.rs`, and parts of `mod.rs` in
  `src/engine/develop`): from craft-libs (https://github.com/storytold/craft-libs) and LightCraft (https://github.com/storytold/lightcraft), changed for Photos.
  Their license is the same MIT license as just above, with these lines: Copyright (c) 2026 ArtCraft Team and the craft-libs
  contributors; Copyright (c) 2026 ArtCraft Team and the LightCraft contributors.
- `assets/models/eraser.onnx`: how LaMa (Apache 2.0, see below) is put together, without its numbers.
- `assets/models/letters*.gz`: the letters the readers of words in photos know, from PaddleOCR (Apache 2.0).
- JPEG XL photos are read with jxl-rs (https://github.com/libjxl/jxl-rs). Its license, BSD-3-Clause:

  > Copyright (c) the JPEG XL Project Authors.
  > All rights reserved.
  >
  > Redistribution and use in source and binary forms, with or without
  > modification, are permitted provided that the following conditions are met:
  >
  > 1. Redistributions of source code must retain the above copyright notice, this
  >    list of conditions and the following disclaimer.
  >
  > 2. Redistributions in binary form must reproduce the above copyright notice,
  >    this list of conditions and the following disclaimer in the documentation
  >    and/or other materials provided with the distribution.
  >
  > 3. Neither the name of the copyright holder nor the names of its
  >    contributors may be used to endorse or promote products derived from
  >    this software without specific prior written permission.
  >
  > THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
  > AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
  > IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
  > DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
  > FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
  > DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
  > SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
  > CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
  > OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
  > OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
- libjpeg-turbo 3.1.0 (IJG and BSD-3-Clause, https://libjpeg-turbo.org), which turns JPEGs without loss. This software is based
  in part on the work of the Independent JPEG Group. Its license files are in `usr/share/licenses/drivedeck-photos`, or `licences`
  on Windows.
- Fonts: Familjen Grotesk and IBM Plex Mono (SIL Open Font License 1.1).

## Fetched when you ask for it

- Street maps and exact places: OpenStreetMap (© OpenStreetMap contributors, ODbL).
- People and pets: YuNet (MIT, Shiqi Yu) and SFace (Apache 2.0), from the OpenCV model zoo; YOLOX-tiny (Apache 2.0,
  Megvii); DINOv2-small (Apache 2.0, Meta).
- Taking things out of photos: big-lama (Apache 2.0, Roman Suvorov and others, Samsung,
  https://github.com/advimman/lama). The strong eraser: Moebius (HUSTVL License 1.0, HUST Vision Lab and VIVO AI Lab,
  https://github.com/hustvl/Moebius), as made into ONNX by Simon Willison
  (https://huggingface.co/simonw/Moebius-ONNX).
- Blurring the background: BiRefNet lite (MIT, Peng Zheng and others, https://github.com/ZhengPeng7/BiRefNet), as made
  into ONNX by Studio Ludens (https://huggingface.co/studioludens/birefnet-lite-512).
- Suggested crops: YuNet and YOLOX-tiny, as for People.
- Search by what's in photos: SigLIP 2 base (Apache 2.0, Google).
- Search by the words in photos: PP-OCRv6 small, and PP-OCRv5 mobile for Cyrillic and Korean (Apache 2.0, PaddlePaddle,
  https://github.com/PaddlePaddle/PaddleOCR; the last two as made into ONNX by the oar-ocr project,
  https://github.com/GreatV/oar-ocr).

## System libraries

HEIC photos are read with libheif (LGPL-3.0) and videos are played with mpv's library (LGPL-2.1 or GPL-2.0, as your
system builds it). RAW photos that hold only a small picture are developed with LibRaw (LGPL-2.1 or CDDL-1.0).
The .deb and .rpm use the ones of your system.

The AppImage carries unmodified copies of these and of what they need, from Ubuntu. Inside it,
`usr/share/doc/<package>/copyright` holds each one's license, and
`usr/share/licenses/drivedeck-photos/BUNDLED-LIBRARIES.txt` lists the exact source package and version of each. Their
source is available from `https://launchpad.net/ubuntu/+source/<source>/<version>`, or with
`apt-get source <source>=<version>` on that Ubuntu. If you can't get it there, open an issue and it will be provided.
