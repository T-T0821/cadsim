# motioncheck と同じコード

[motioncheck](https://github.com/T-T0821/motioncheck) は、plantwright から「装置の動きと干渉を確かめる」ところだけを取り出して作り直したツールです。
形状カーネルと動画の書き出しは、plantwright のものをほぼそのまま写して使っています。
共通のリポジトリ(crate)には分けず、両方に同じファイルを置いています(持ち主の判断)。

そのため、下の表のファイルを直したら、motioncheck の同じファイルにも同じ直しを入れます(逆も同じ)。
片方だけ直すと、片方にだけバグが残ります。

## 対になっているファイル

2026-12-26 に両方の main を比べた結果です。

| plantwright (`crates/plantwright_core/`) | motioncheck (`crates/motioncheck_core/`) | 違い |
| --- | --- | --- |
| `vendor/smlib/` | `vendor/smlib/` | `SMLib/inc/SmConfig.h` の1行だけ(下の「手元での変更」) |
| `cpp/kernel.cpp` | `cpp/kernel.cpp` | 1行目のコメントのアプリ名だけ |
| `cpp/ops.cpp` | `cpp/ops.cpp` | 同じ |
| `src/kernel/mod.rs` | `src/kernel/mod.rs` | 同じ |
| `src/kernel/ffi.rs` | `src/kernel/ffi.rs` | 同じ |
| `src/kernel/ops.rs` | `src/kernel/ops.rs` | 同じ |
| `src/kernel/model.rs` | `src/kernel/model.rs` | 同じ |
| `src/kernel/brep.rs` | `src/kernel/brep.rs` | plantwright にだけブラウザ版 (wasm32) 用の読み書き (`libc_file`) がある。一時ファイルの名前のアプリ名 |
| `src/video/mp4.rs` | `src/export/mp4.rs` | 同じ(置き場所だけ違う) |
| `src/formats/step/brep.rs` | `src/scene/step/brep.rs` | 親モジュールの関数を呼ぶ道筋 (`super::` と `super::read::`) だけ |
| `build.rs` | `build.rs` | plantwright にだけブラウザ版 (wasi-sdk) のビルドがある。静的ライブラリの名前 |

直すときの決まり:

- 上のファイルのバグを直したら、motioncheck にも同じ直しの PR を出す(出せないときは、PR の説明に「motioncheck にも要る」と書く)。
- 「違い」の列にあるもの(アプリ名・ブラウザ版のための分岐・置き場所)は、片方にだけあってよい。それ以外の違いを増やさない。
- ファイルを足したり置き場所を変えたりしたら、この表を直す。

## SMLib の出どころ

| | |
| --- | --- |
| 元 | NVIDIA の [usd-brep](https://github.com/NVIDIA-Omniverse/usd-brep) |
| 版 | v1.0.1(`vendor/smlib/VERSION`) |
| 取り込んだもの | `source/SMLib` と `source/SM_API`(`vendor/smlib/SMLib`・`vendor/smlib/SM_API`)と `LICENSE` |
| ライセンス | Apache-2.0(扱いは [licenses.md](licenses.md)) |

### 手元での変更

ソースには手を加えない方針で、いまの変更は1か所だけです。

- `SMLib/inc/SmConfig.h`: ブラウザ版 (wasi-sdk) には C++ の例外がないので、`build.rs` が定義する `SM_NO_EXCEPTIONS` を見て例外を使わないようにする1行と、その注記([web-demo.md](web-demo.md))。

  ```diff
  -#ifndef _DEBUG
  +// plantwright: WebAssembly (wasi-sdk) builds have no C++ exceptions, so build.rs defines SM_NO_EXCEPTIONS there
  +#if !defined(_DEBUG) && !defined(SM_NO_EXCEPTIONS)
  ```

motioncheck の `vendor/smlib/` は、この1行を除いて plantwright と同じです(ブラウザ版がないので変更なし)。

SMLib を新しい版にするときは、両方の `vendor/smlib/` を同じ版にそろえ、上の変更を入れ直し、`VERSION` とこの表を直します。
