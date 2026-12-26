# コードの構成

plantwright のコードは **機能ごとのフォルダ** に分けます。1つの機能は、同じ名前のフォルダ2つにまとまります。

| 場所 | 置くもの |
| --- | --- |
| `crates/plantwright_core/src/<機能>/` | Bevy・egui を使わないもの全部。データの型、計算、プロジェクトファイルの JSON の形、ファイル形式、通信。単体テストもここ |
| `src/features/<機能>/` | Bevy のプラグイン・システム・3D 表示と、egui の画面 |

たとえば工程シミュレーションを読むなら `crates/plantwright_core/src/flow/` と `src/features/flow/` の2か所だけを開けば足ります。

## 全体の地図

```text
Cargo.toml                 ワークスペース + アプリ (package 名 plantwright)
src/                       アプリ (Bevy・egui)。assets/ の場所を変えないようにルートに置く
├── main.rs                App を作り、土台と機能のプラグインを足すだけ
├── document/              土台: モデルの Resource・選択・元に戻す・開く/保存・取り込み・ファイルのダイアログ
├── viewport/              土台: 3D 表示・カメラ・ギズモ・クリックでの選択・画質・工場の建屋・歩行・ショートカット
├── ui/                    土台: 画面の枠 (メニュー・ツールレール・部品の木・プロパティ・状態表示・テーマ・共通部品・フォント)
├── features/              機能ごと。1 フォルダ = 1 プラグイン
│   ├── mod.rs             FeaturePlugins (機能のプラグインを並べるだけ)
│   └── motion/ plc/ flow/ conveyor/ line/ floor/ safety/ physics/ annotation/ drawing/ site/ ...
└── dev/                   開発用: 負荷テストのシーン、FPS の計測
assets/web_demo/           ブラウザ版のデモ (WebAssembly) のページと、形状カーネルが呼ぶ WASI の関数の代わり (docs/web-demo.md)
crates/
└── plantwright_core/      Bevy・egui を使わないもの全部
    ├── build.rs           形状カーネル SMLib (C++) をビルドしてリンクする
    ├── vendor/smlib/      SMLib のソース (NVIDIA usd-brep。手を加えない。ブラウザ版のために SmConfig.h の1行だけ足した。出どころと motioncheck との対は shared-code.md)
    ├── cpp/               SMLib を Rust から呼ぶための C の関数 (kernel.cpp: 作成・ブーリアン・テッセレーションなど、ops.cpp: フィレット・シェル・スイープ・質量特性など)
    └── src/
        ├── model.rs  shape.rs  math.rs  bvh.rs  part_mesh.rs   設計データ・形状・表示用メッシュ (機能をまたぐもの)
        ├── kernel/        形状カーネル: B-rep の作成・変形・ブーリアン・テッセレーション・保存 (`Brep`)
        ├── history/       元に戻す履歴
        ├── formats/       機能をまたぐ 3D の形式 (STEP・glTF・OBJ・STL・USD・Web ビューア)。STEP は step/ (構成の読み込みと、形状の組み立て brep.rs)。memory_files.rs は埋め込みファイルを読む (ブラウザ版)
        ├── background.rs  重い処理を別スレッドで動かす (ブラウザ版はその場で)
        └── motion/ plc/ flow/ conveyor/ line/ ...   アプリの features/ と同じ名前
```

ブラウザ版 (wasm32) で使えないもの (ファイル・スレッド・ソケット・時計) の扱いは [web-demo.md](web-demo.md)。

## 決まり

1. **crate は「Bevy・egui を使うかどうか」だけで分ける。** 計算も JSON・Excel・Modbus も、Bevy を使わなければ `plantwright_core`。この線のおかげで、計算のテストは Bevy をビルドせずに速く回り、アプリを直したときの再コンパイルも小さく済む。
2. **再公開で中継しない。** アプリは `use plantwright_core::flow::sim;` のように実体の場所をそのまま書く。例外は、ブラウザ版 (wasm32) で中身を差し替えるもの (`document/dialog.rs` の `FileDialog`) だけ。
3. **`Resource` は core の型に直接付ける。** `plantwright_core` は `bevy_ecs`(描画を含まない ECS だけ)に依存してよい。`Resource` を付けるためだけの包み型は作らない。
4. **トレイトは本当に入れ替えるものだけ。** PLC との接続 (Modbus・SLMP・OPC UA)、生成 AI、テストで偽物を差すものなど。実装が1つなら普通の関数・メソッドにする。
5. **機能同士の受け渡しは Bevy の Event か core の型で。** ほかの機能の `systems.rs` を直接 `use` しない。
6. **プラグインは自分の Resource を自分で登録する。**

## 機能フォルダの中のファイル名

| 場所 | ファイル | 中身 |
| --- | --- | --- |
| core | `mod.rs` | 機能の説明 (`//!`) と、外へ出す型の `pub use` だけ |
| | `model.rs` | データの型 |
| | 中身を表す名前 (`sim.rs`・`kinematics.rs` など) | 計算。テストは同じファイルの `#[cfg(test)]`。800 行を超えて `sim/` のように子モジュールに分けたら、テストは `sim/tests.rs` に置く |
| | `record.rs` | プロジェクトファイルの JSON の形 (serde) |
| | 形式の名前 (`xlsx.rs`・`slmp.rs` など) | その機能だけが使うファイル形式・通信 |
| アプリ | `mod.rs` | `XxxPlugin` と、その機能の Resource・Event の登録。ここを読めば何がいつ動くか分かる |
| | `systems.rs` | 毎フレームの Bevy システム |
| | `view.rs` | 3D に置くもの (メッシュ・線・色) |
| | `panel.rs` または `panel/` | egui のウィンドウ。複数あれば `panel/staff.rs` のように分ける |

- 合わないものは無理に作らず、要るファイルだけ置く。
- `ui.rs`・`*_ui.rs`・`usecase.rs`・`domain/`・`adapter/` という名前は使わない。
- 1ファイルはおよそ 800 行まで。超えたら画面の区切りや計算の段階で分ける。

## まだ決まりどおりでないところ

前の構成 (Clean Architecture の4層、`cadsim_core` / `cadsim_io` の2つの crate) からの移行で、次が残っています。手を入れるついでに直してください。

- **Bevy を使わないのにアプリ側にあるもの。** ほかのアプリ側の型を使っているため、そのままでは core に移せない。
  - `src/document/project/{file, document}.rs` … プロジェクトファイルの形と開く・保存の手順。寸法 (`features::annotation`)・取り込んだアニメーション・標準部品の配置の型がアプリ側にある
  - `src/features/result_export/report/` … 干渉チェックに渡す形 (`features::simulation` の `Pose`・`TriMesh`) を使う
  - `src/viewport/defeature.rs` … 表示用メッシュの簡略化 (`bevy::math` を使っている)
  - `src/features/annotation/geometry.rs` … 部品の頂点・稜線・面と寸法の値の計算 (`bevy::math` の `DVec3` と Bevy のシステムが混ざっている)
- **800 行を超えるファイル。** `plantwright_core` の `formats/usd.rs`・`model.rs`・`motion/chart.rs`・`conveyor/sim.rs`・`formats/step/mod.rs`・`floor/agv_sim.rs`・`drawing/mod.rs`・`floor/figure.rs`・`formats/step/brep.rs`・`modeling/shape_tool.rs`・`motion/record.rs`、アプリの `features/flow/panel/mod.rs`・`viewport/parts.rs`・`features/motion/panel/robot.rs`・`ui/menu.rs`・`viewport/defeature.rs`。分けるときは、`flow/sim/`・`features/motion/panel/`・`features/annotation/` のように中身を動かすだけにして (振る舞いは変えない)、元のファイルには型と入口を残す。
- **自分の Resource を `main.rs` で登録しているもの。** `Model`・`Selection`・`GizmoTool`。プラグインの順番に関わるので、動かすときは画面を確かめる。
