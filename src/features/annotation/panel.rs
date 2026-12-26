//! 「寸法・注記」パネル

use super::geometry::{parts_exist, value_text};
use super::systems::Mode;
use super::*;

fn mode_hint(tool: &AnnotateTool) -> &'static str {
    match (tool.mode, tool.first.is_some()) {
        (Mode::Off, _) => "道具を選んでビューをクリックすると、寸法や注記を置けます",
        (Mode::PointDistance, false) => "1点目をクリック (頂点・辺の中点・面の中心に吸着)",
        (Mode::PointDistance, true) => "2点目をクリック (Esc で取り消し)",
        (Mode::EdgeLength, _) => "長さを測る辺をクリック",
        (Mode::FaceDistance, false) => "1つ目の面をクリック",
        (Mode::FaceDistance, true) => "2つ目の面をクリック (Esc で取り消し)",
        (Mode::Note, _) => "注記を付ける場所をクリック。文字は下の欄で編集",
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn annotation_panel(
    mut contexts: EguiContexts,
    model: Res<Model>,
    cache: Res<GeometryCache>,
    mut annotations: ResMut<Annotations>,
    mut tool: ResMut<AnnotateTool>,
    mut selection: ResMut<Selection>,
    mut measure: ResMut<MeasureTool>,
    mut history: ResMut<History>,
    mut dock: ResMut<Dock>,
) -> Result {
    let Some(window) = dock::panel(contexts.ctx_mut()?, Tool::Annotation, &dock) else {
        // パネルを閉じたら、置きかけの寸法もやめる (クリックで部品を選べるように戻す)
        if tool.mode != Mode::Off {
            tool.mode = Mode::Off;
            tool.first = None;
        }
        return Ok(());
    };
    let mut open = true;
    window.open(&mut open).show(contexts.ctx_mut()?, |ui| {
        ui.horizontal_wrapped(|ui| {
            for mode in Mode::ALL {
                if ui
                    .selectable_label(tool.mode == mode, mode.label())
                    .clicked()
                {
                    tool.mode = mode;
                    tool.first = None;
                    if mode != Mode::Off {
                        // ギズモがクリックを横取りしないよう、部品の選択を外す
                        selection.clear();
                        if measure.active {
                            measure.set_active(false);
                        }
                    }
                }
            }
        });
        ui.weak(mode_hint(&tool));
        ui.checkbox(&mut annotations.visible, "寸法と注記を表示");
        ui.separator();

        // 部品を消した寸法は、元に戻すときのために残っているが一覧には出さない
        let shown = |a: &&Annotation| parts_exist(&a.kind, &model, &cache);
        if !annotations.items.iter().any(|a| shown(&a)) {
            ui.weak("寸法・注記はまだありません");
            return;
        }
        let mut delete = None;
        let mut select = None;
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .show(ui, |ui| {
                for annotation in annotations.items.iter().filter(shown) {
                    ui.horizontal(|ui| {
                        let text = format!(
                            "{}  {}",
                            annotation.kind.label(),
                            value_text(&annotation.kind, &model, &cache)
                        );
                        let selected = annotations.selected == Some(annotation.id);
                        if ui.selectable_label(selected, text).clicked() {
                            select = Some((!selected).then_some(annotation.id));
                        }
                        if ui.small_button("削除").clicked() {
                            delete = Some(annotation.id);
                        }
                    });
                }
            });
        if let Some(selected) = select {
            annotations.selected = selected;
        }
        let before = annotations.items.clone();
        if let Some(id) = delete {
            let label = before
                .iter()
                .find(|a| a.id == id)
                .map_or("", |a| a.kind.label());
            let label = format!("{label}を削除");
            annotations.items.retain(|a| a.id != id);
            if annotations.selected == Some(id) {
                annotations.selected = None;
            }
            record_change(&mut history, &label, before.clone(), &annotations.items);
        }

        let selected = annotations.selected;
        if let Some(Annotation {
            kind: AnnotationKind::Note { text, .. },
            ..
        }) = annotations
            .items
            .iter_mut()
            .find(|a| Some(a.id) == selected)
        {
            ui.separator();
            ui.label("注記の文字");
            let response = ui.add(
                egui::TextEdit::multiline(text)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
            if tool.focus_note {
                response.request_focus();
                tool.focus_note = false;
            }
            // 打ち始めの一覧を覚えておき、入力欄から離れたときに1件の履歴にする
            if response.gained_focus() {
                tool.note_before = Some(before.clone());
            }
            if response.lost_focus()
                && let Some(note_before) = tool.note_before.take()
            {
                record_change(&mut history, "注記を編集", note_before, &annotations.items);
            }
        }
        ui.separator();
        if ui.button("すべて削除").clicked() {
            let before = annotations.items.clone();
            annotations.items.clear();
            annotations.selected = None;
            record_change(
                &mut history,
                "寸法と注記をすべて削除",
                before,
                &annotations.items,
            );
        }
    });
    if !open {
        dock.set_open(Tool::Annotation, false);
    }
    Ok(())
}

impl AnnotateTool {
    /// ビューの下に出す案内 (寸法・注記を置いている間だけ)
    pub fn hint(&self) -> Option<String> {
        let text = match (self.mode, self.first.is_some()) {
            (Mode::Off, _) => return None,
            (Mode::PointDistance, false) => "1点目の頂点か面をクリックしてください (Esc でやめる)",
            (Mode::PointDistance, true) => {
                "2点目をクリックすると点間の寸法を置きます (Esc で1点目を取り消し)"
            }
            (Mode::EdgeLength, _) => "辺をクリックすると長さの寸法を置きます (Esc でやめる)",
            (Mode::FaceDistance, false) => "1つ目の面をクリックしてください (Esc でやめる)",
            (Mode::FaceDistance, true) => {
                "2つ目の面をクリックすると面間の寸法を置きます (Esc で1つ目を取り消し)"
            }
            (Mode::Note, _) => "注記を付ける場所をクリックしてください (Esc でやめる)",
        };
        Some(text.to_owned())
    }
}
