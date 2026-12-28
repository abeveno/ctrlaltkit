//! Các bảng bên phải: danh sách đoạn, track và thông tin file.

use std::collections::BTreeMap;
use std::path::PathBuf;

use eframe::egui::{self, RichText, vec2};
use fc_capture::tr;
use fc_cut::tracks::{DISPOSITIONS, Track};
use fc_cut::{Kind, Media, time};

use super::super::{ACCENT, FAILURE, file_name};
use super::document::Document;
use super::timeline::color;

/// Việc mà các bảng nhờ cửa sổ làm.
pub enum Ask {
    Seek(f64),
    PlaySegment(usize),
    /// Đổi track tiếng để nghe và vẽ dạng sóng.
    Listen(usize),
    AddTracks(PathBuf),
    CoverFromFrame,
    Shift,
    Filter,
}

/// Ô nhập giờ: chỉ nhận khi rời ô, và chỉ khi đọc được.
pub fn time_field(ui: &mut egui::Ui, id: egui::Id, value: f64) -> Option<f64> {
    let typing = ui.memory(|m| m.has_focus(id));
    let mut text = ui.data(|d| d.get_temp::<String>(id)).filter(|_| typing).unwrap_or_else(|| time::clock(value));
    let bad = typing && time::parse(&text).is_none();
    let mut edit = egui::TextEdit::singleline(&mut text).id(id).desired_width(104.0).font(egui::TextStyle::Monospace);
    if bad {
        edit = edit.text_color(FAILURE);
    }
    let response = ui.add(edit);
    if response.lost_focus() {
        ui.data_mut(|d| d.remove_temp::<String>(id));
        if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            return time::parse(&text).filter(|t| (t - value).abs() > 0.0005);
        }
    } else if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    }
    None
}

/// Dòng thêm thẻ mới; trả tên và giá trị khi bấm Thêm.
fn new_tag(ui: &mut egui::Ui, salt: &str) -> Option<(String, String)> {
    let id = ui.id().with(("new tag", salt));
    let (mut key, mut value): (String, String) = ui.data(|d| d.get_temp(id)).unwrap_or_default();
    let mut added = None;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut key).desired_width(80.0).hint_text(tr("name", "tên thẻ")));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let usable = !key.trim().is_empty() && !key.contains(['=', '\n']);
            let clicked = ui.add_enabled(usable, egui::Button::new(tr("Add", "Thêm"))).clicked();
            ui.add(egui::TextEdit::singleline(&mut value).desired_width(ui.available_width()).hint_text(tr("value", "giá trị")));
            if clicked {
                added = Some((key.trim().to_owned(), std::mem::take(&mut value)));
                key.clear();
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(id, (key, value)));
    added
}

/// Sửa thẻ có sẵn; `changes` chỉ giữ những gì khác bản gốc, giá trị rỗng là xoá.
fn tags_editor(ui: &mut egui::Ui, salt: &str, original: &[(String, String)], changes: &mut BTreeMap<String, String>) {
    let mut keys: Vec<String> = original.iter().map(|(k, _)| k.clone()).collect();
    keys.extend(changes.keys().filter(|k| !original.iter().any(|(o, _)| o.eq_ignore_ascii_case(k))).cloned());
    for key in keys {
        ui.horizontal(|ui| {
            let source = original.iter().find(|(k, _)| *k == key).map(|(_, v)| v.as_str()).unwrap_or_default();
            let mut value = changes.get(&key).cloned().unwrap_or_else(|| source.to_owned());
            let label = RichText::new(&key);
            let label = if changes.contains_key(&key) { label.color(ACCENT) } else { label };
            let size = vec2(90.0, ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_size(size);
                ui.add(egui::Label::new(label).truncate()).on_hover_text(&key);
            });
            let (changed, removed) = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let removed = ui.small_button("×").on_hover_text(tr("Remove this tag", "Xoá thẻ này")).clicked();
                    (ui.add(egui::TextEdit::singleline(&mut value).desired_width(ui.available_width())).changed(), removed)
                })
                .inner;
            if removed {
                value.clear();
            }
            if changed || removed {
                if value == source {
                    changes.remove(&key);
                } else {
                    changes.insert(key, value);
                }
            }
        });
    }
    if let Some((key, value)) = new_tag(ui, salt) {
        changes.insert(key, value);
    }
}

pub fn segments(ui: &mut egui::Ui, document: &mut Document, focus_name: &mut bool, time: f64) -> Option<Ask> {
    let mut ask = None;
    let selected = document.segments.iter().filter(|s| s.selected && s.end.is_some()).count();
    ui.horizontal(|ui| {
        ui.label(format!("{selected}/{} {}", document.segments.len(), tr("segments to export", "đoạn sẽ xuất")));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.monospace(time::clock(document.selected_length()));
        });
    });
    if document.segments.is_empty() {
        ui.weak(tr(
            "No segment yet: the whole file is exported.\nGo to a point and press I to start a segment, then O to end it.",
            "Chưa có đoạn nào: cả file sẽ được xuất.\nTới chỗ cần rồi bấm I để bắt đầu một đoạn, bấm O để kết thúc.",
        ));
    }

    let mut moved = None;
    let mut removed = None;
    let mut only = None;
    let mut doubled = None;
    let editor_height = if document.segment().is_some() { 210.0 } else { 0.0 };
    egui::ScrollArea::vertical().id_salt("segments").auto_shrink([false, true]).max_height((ui.available_height() - editor_height).max(90.0)).show(ui, |ui| {
        for index in 0..document.segments.len() {
            let current = index == document.current;
            let frame = egui::Frame::new().inner_margin(4.0).corner_radius(4.0).fill(if current { ui.visuals().widgets.active.weak_bg_fill } else { egui::Color32::TRANSPARENT });
            let row = frame.show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let mut selected = document.segments[index].selected;
                    let handle = ui.add(egui::Label::new(RichText::new("≡").color(color(index))).selectable(false).sense(egui::Sense::drag())).on_hover_cursor(egui::CursorIcon::Grab);
                    handle.dnd_set_drag_payload(index);
                    if ui.checkbox(&mut selected, "").on_hover_text(tr("Export this segment", "Xuất đoạn này")).changed() {
                        document.checkpoint();
                        document.segments[index].selected = selected;
                    }
                    let segment = &document.segments[index];
                    let range = segment.end.map_or_else(|| time::clock(segment.start), |e| format!("{} → {}", time::clock(segment.start), time::clock(e)));
                    let title = if segment.name.is_empty() { format!("{}", index + 1) } else { format!("{}  {}", index + 1, segment.name) };
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.add(egui::Label::new(RichText::new(title).strong()).truncate().selectable(false));
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(range).size(12.0)).selectable(false));
                            if segment.end.is_some() {
                                ui.add(egui::Label::new(RichText::new(time::short(segment.length())).size(12.0).weak()).selectable(false));
                            }
                        });
                    });
                });
            });
            let response = ui.interact(row.response.rect, ui.id().with(("row", index)), egui::Sense::hover());
            // Ô đánh dấu và tay cầm nằm bên trái phải nhận được cú bấm của mình.
            let body = egui::Rect::from_min_max(row.response.rect.min + vec2(58.0, 0.0), row.response.rect.max);
            let body = ui.interact(body, ui.id().with(("body", index)), egui::Sense::click());
            if body.clicked() {
                ask = document.jump_to(index).map(Ask::Seek);
            }
            if body.double_clicked() {
                ask = Some(Ask::PlaySegment(index));
            }
            body.context_menu(|ui| {
                let item = |ui: &mut egui::Ui, text: &str| {
                    let clicked = ui.button(text).clicked();
                    if clicked {
                        ui.close_menu();
                    }
                    clicked
                };
                if item(ui, tr("Play", "Phát đoạn này")) {
                    ask = Some(Ask::PlaySegment(index));
                }
                if item(ui, tr("Export only this one", "Chỉ xuất đoạn này")) {
                    only = Some(index);
                }
                if item(ui, tr("Duplicate", "Nhân đôi")) {
                    doubled = Some(index);
                }
                if index > 0 && item(ui, tr("Move up", "Đưa lên")) {
                    moved = Some((index, index - 1));
                }
                if index + 1 < document.segments.len() && item(ui, tr("Move down", "Đưa xuống")) {
                    moved = Some((index, index + 1));
                }
                if item(ui, tr("Remove", "Bỏ đoạn này")) {
                    removed = Some(index);
                }
            });
            if response.dnd_hover_payload::<usize>().is_some() {
                let line = row.response.rect;
                ui.painter().hline(line.x_range(), line.top(), egui::Stroke::new(2.0, ACCENT));
            }
            if let Some(from) = response.dnd_release_payload::<usize>() {
                moved = Some((*from, index));
            }
        }
    });
    if let Some((from, to)) = moved {
        document.move_segment(from, to);
    }
    if let Some(index) = removed {
        document.remove(index);
    }
    if let Some(index) = doubled {
        document.duplicate(index);
    }
    if let Some(index) = only {
        document.checkpoint();
        document.segments.iter_mut().enumerate().for_each(|(i, s)| s.selected = i == index);
    }

    let index = document.current;
    if document.segments.get(index).is_none() {
        return ask;
    }
    ui.separator();
    let id = egui::Id::new(("segment name", index));
    let mut name = document.segments[index].name.clone();
    let field = ui.add(egui::TextEdit::singleline(&mut name).id(id).desired_width(f32::INFINITY).hint_text(tr("Label of the segment", "Nhãn của đoạn")));
    if std::mem::take(focus_name) {
        field.request_focus();
    }
    if field.gained_focus() {
        document.checkpoint();
    }
    if field.changed() {
        document.segments[index].name = name;
        document.dirty = true;
    }
    let (start, end) = (document.segments[index].start, document.segments[index].end);
    let duration = document.duration();
    ui.horizontal(|ui| {
        if let Some(start) = time_field(ui, egui::Id::new(("start", index)), start) {
            if start < end.unwrap_or(duration + 1.0) && start <= duration {
                document.checkpoint();
                document.segments[index].start = start;
                ask = Some(Ask::Seek(start));
            }
        }
        ui.label("→");
        match end {
            Some(end) => {
                if let Some(end) = time_field(ui, egui::Id::new(("end", index)), end) {
                    if end > start {
                        document.checkpoint();
                        document.segments[index].end = Some(end.min(duration));
                        ask = Some(Ask::Seek(end.min(duration)));
                    }
                }
            }
            None => {
                ui.weak(tr("marker", "mốc đánh dấu"));
            }
        }
    });
    if end.is_some() && !document.keyframes.is_empty() {
        if let Some(key) = fc_cut::keyframes::before(&document.keyframes, start).filter(|k| start - k > 0.01) {
            ui.horizontal_wrapped(|ui| {
                ui.weak(format!("{} {} (−{:.2} s)", tr("Previous keyframe:", "Keyframe liền trước:"), time::clock(key), start - key));
                if ui.link(tr("start there", "bắt đầu từ đó")).clicked() {
                    document.checkpoint();
                    document.segments[index].start = key;
                    ask = Some(Ask::Seek(key));
                }
            });
        }
    }
    ui.collapsing(format!("{} ({})", tr("Tags of the segment", "Thẻ của đoạn"), document.segments[index].tags.len()), |ui| {
        let mut gone = None;
        for (key, value) in &mut document.segments[index].tags {
            ui.horizontal(|ui| {
                ui.label(key);
                document.dirty |= ui.add(egui::TextEdit::singleline(value).desired_width((ui.available_width() - 30.0).max(60.0))).changed();
                if ui.small_button("×").clicked() {
                    gone = Some(key.clone());
                }
            });
        }
        if let Some(key) = gone {
            document.checkpoint();
            document.segments[index].tags.remove(&key);
        }
        if let Some((key, value)) = new_tag(ui, "segment") {
            document.checkpoint();
            document.segments[index].tags.insert(key, value);
        }
    });
    ui.horizontal(|ui| {
        if ui.button(tr("Shift...", "Dời giờ...")).clicked() {
            ask = Some(Ask::Shift);
        }
        if ui.button(tr("Select by...", "Chọn theo...")).clicked() {
            ask = Some(Ask::Filter);
        }
        if ui.add_enabled(document.segments[index].contains(time), egui::Button::new(tr("Split here (B)", "Tách ở đây (B)"))).clicked() {
            document.split(time);
        }
    });
    ask
}

fn kind_name(kind: Kind, cover: bool) -> &'static str {
    match kind {
        Kind::Video if cover => tr("Cover", "Ảnh bìa"),
        Kind::Video => tr("Video", "Hình"),
        Kind::Audio => tr("Audio", "Tiếng"),
        Kind::Subtitle => tr("Subtitles", "Phụ đề"),
        Kind::Data => tr("Data", "Dữ liệu"),
        Kind::Attachment => tr("Attachment", "Đính kèm"),
    }
}

fn disposition_name(name: &str) -> &'static str {
    match name {
        "default" => tr("default", "mặc định"),
        "original" => tr("original language", "ngôn ngữ gốc"),
        "dub" => tr("dubbed", "lồng tiếng"),
        "comment" => tr("commentary", "bình luận"),
        "forced" => tr("forced", "luôn hiện"),
        "hearing impaired" => tr("hearing impaired", "cho người khiếm thính"),
        "visual impaired" => tr("visually impaired", "cho người khiếm thị"),
        "captions" => tr("captions", "phụ đề ẩn"),
        "descriptions" => tr("descriptions", "mô tả"),
        _ => tr("cover picture", "ảnh bìa"),
    }
}

pub fn tracks(ui: &mut egui::Ui, document: &mut Document, listening: Option<usize>) -> Option<Ask> {
    let mut ask = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr("Add tracks from a file...", "Thêm track từ file khác...")).on_hover_text(tr("Sound, subtitles, or a cover picture", "Tiếng, phụ đề hoặc ảnh bìa")).clicked() {
            ask = rfd::FileDialog::new().pick_file().map(Ask::AddTracks);
        }
        if document.has_video() && ui.button(tr("Cover from this frame", "Lấy khung hình này làm ảnh bìa")).clicked() {
            ask = Some(Ask::CoverFromFrame);
        }
    });
    let mut dropped = None;
    egui::ScrollArea::vertical().id_salt("tracks").auto_shrink([false, false]).show(ui, |ui| {
        let sources = document.sources.len();
        for (index, track) in document.tracks.iter_mut().enumerate() {
            if sources > 1 && (index == 0 || track.stream.index == 0) {
                let source = &mut document.sources[track.source];
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(file_name(&source.media.path)).strong()).truncate());
                    if track.source > 0 && ui.small_button("×").on_hover_text(tr("Remove this file", "Bỏ file này")).clicked() {
                        dropped = Some(track.source);
                    }
                });
                if track.source > 0 && !source.is_picture() {
                    ui.horizontal(|ui| {
                        ui.label(tr("Shift by", "Dời đi"));
                        ui.add(egui::DragValue::new(&mut source.shift).speed(0.01).fixed_decimals(3).suffix(" s"));
                    });
                }
            }
            track_row(ui, index, track, listening, &mut ask);
        }
    });
    if let Some(source) = dropped {
        document.remove_source(source);
    }
    ask
}

fn track_row(ui: &mut egui::Ui, index: usize, track: &mut Track, listening: Option<usize>, ask: &mut Option<Ask>) {
    let cover = track.is_cover();
    ui.push_id(("track", index), |ui| {
        ui.horizontal(|ui| {
            ui.checkbox(&mut track.enabled, "").on_hover_text(tr("Keep this track in the output", "Giữ track này trong file xuất"));
            let mut text = RichText::new(format!("{} {}", kind_name(track.stream.kind, cover), track.stream.codec)).strong();
            if track.is_changed() {
                text = text.color(ACCENT);
            }
            ui.label(text);
            let language = track.tag("language").to_owned();
            if !language.is_empty() && language != "und" {
                ui.label(language);
            }
            let title = track.tag("title").to_owned();
            ui.add(egui::Label::new(RichText::new(title).weak()).truncate());
            if track.source == 0 && track.stream.kind == Kind::Audio {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.selectable_label(listening == Some(track.stream.index), tr("Listen", "Nghe")).clicked() {
                        *ask = Some(Ask::Listen(track.stream.index));
                    }
                });
            }
        });
        ui.indent("more", |ui| {
            ui.collapsing(tr("Details", "Chi tiết"), |ui| {
                ui.add(egui::Label::new(RichText::new(&track.stream.details).size(12.0).weak()).wrap());
                for (key, name) in [("language", tr("Language (3 letters)", "Ngôn ngữ (3 chữ, vie)")), ("title", tr("Title", "Tên track"))] {
                    ui.horizontal(|ui| {
                        ui.label(name);
                        let mut value = track.tag(key).to_owned();
                        if ui.add(egui::TextEdit::singleline(&mut value).desired_width(ui.available_width())).changed() {
                            track.set_tag(key, value);
                        }
                    });
                }
                if track.stream.kind == Kind::Video && !cover {
                    let turned = track.rotation.unwrap_or(-track.stream.rotation.round() as i32).rem_euclid(360);
                    egui::ComboBox::from_label(tr("Rotation", "Góc xoay")).selected_text(format!("{turned}°")).show_ui(ui, |ui| {
                        for angle in [0, 90, 180, 270] {
                            if ui.selectable_label(turned == angle, format!("{angle}°")).clicked() {
                                track.rotation = Some(angle);
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    ui.label(tr("Codec tag", "Mã codec"));
                    ui.add(egui::TextEdit::singleline(&mut track.codec_tag).desired_width(70.0).char_limit(4).hint_text("hvc1"));
                });
                ui.horizontal_wrapped(|ui| {
                    for name in DISPOSITIONS {
                        let mut on = track.dispositions.iter().any(|d| d == name);
                        if ui.checkbox(&mut on, disposition_name(name)).changed() {
                            track.dispositions.retain(|d| d != name);
                            if on {
                                track.dispositions.push(name.to_owned());
                            }
                        }
                    }
                });
            });
        });
    });
}

/// Dung lượng để đọc, như `1.4 GB`.
fn size_text(bytes: u64) -> String {
    let (value, unit) = match bytes {
        0..1_000_000 => (bytes as f64 / 1e3, "KB"),
        1_000_000..1_000_000_000 => (bytes as f64 / 1e6, "MB"),
        _ => (bytes as f64 / 1e9, "GB"),
    };
    format!("{value:.1} {unit}")
}

fn chapters(ui: &mut egui::Ui, media: &Media) -> Option<Ask> {
    let mut ask = None;
    for (index, chapter) in media.chapters.iter().enumerate() {
        let title = if chapter.title.is_empty() { format!("{} {}", tr("Chapter", "Chương"), index + 1) } else { chapter.title.clone() };
        if ui.link(format!("{}  {title}", time::clock(chapter.start))).clicked() {
            ask = Some(Ask::Seek(chapter.start));
        }
    }
    ask
}

pub fn information(ui: &mut egui::Ui, document: &mut Document) -> Option<Ask> {
    let mut ask = None;
    egui::ScrollArea::vertical().id_salt("information").auto_shrink([false, false]).show(ui, |ui| {
        let media = &document.sources[0].media;
        ui.add(egui::Label::new(RichText::new(media.path.display().to_string()).size(12.0)).wrap());
        ui.label(format!("{}  ·  {}  ·  {}", media.formats.join(", "), time::clock(media.duration), size_text(media.size)));
        if let Some(video) = media.video() {
            ui.label(format!("{}  ·  {}×{}  ·  {:.3} fps  ·  {}", video.codec, video.width, video.height, video.fps, video.pixel_format));
            let keys = document.keyframes.len();
            let state = if document.keyframes_ready { String::new() } else { format!(" ({})", tr("still reading", "đang đọc")) };
            ui.label(format!("{keys} keyframe{state}"));
        }
        ui.separator();
        ui.strong(tr("Tags of the file", "Thẻ của file"));
        tags_editor(ui, "file", &document.sources[0].media.tags, &mut document.changes.tags);
        let media = &document.sources[0].media;
        if !media.chapters.is_empty() {
            ui.separator();
            ui.strong(tr("Chapters", "Chương"));
            ask = chapters(ui, media);
        }
    });
    ask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(size_text(1_500), "1.5 KB");
        assert_eq!(size_text(23_400_000), "23.4 MB");
        assert_eq!(size_text(7_000_000_000), "7.0 GB");
    }
}
