//! Màn hình cài đặt: preset và tuỳ chọn ứng dụng.

use std::path::Path;

use eframe::egui;
use fc_model::lang::{self, Language, tr};
use fc_model::paths::{self, TemplateContext};
use fc_model::preset::BOOK_PAGES;
use fc_model::{Category, HardwareAcceleration, OutputType, PostAction, Preset, Settings, keys};

use fc_model::watch::{Watch, Work};

use super::{FAILURE, Next, primary_button};
use crate::i18n::{self, T, t};

fn same_as_system() -> &'static str {
    if cfg!(windows) { t(T::LanguageAuto) } else { tr("Same as the system", "Theo hệ thống") }
}

/// Đúng một tên trong danh sách vừa được sửa, chứ không phải thêm, bớt hay đổi thứ tự.
fn renamed(before: &[String], after: &[String]) -> Option<(String, String)> {
    if before.len() != after.len() {
        return None;
    }
    let mut changed = before.iter().zip(after).filter(|(a, b)| a != b);
    changed.next().filter(|_| changed.next().is_none()).map(|(a, b)| (a.clone(), b.clone()))
}

/// Thư mục tự làm việc gọi quy trình bằng tên, nên đổi tên thì phải đổi theo.
fn follow(watches: &mut [Watch], old: Work, new: Work) {
    watches.iter_mut().filter(|w| w.work == old).for_each(|w| w.work = new.clone());
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Presets,
    Recipes,
    #[cfg(windows)]
    Automation,
    #[cfg(windows)]
    Typing,
    #[cfg(windows)]
    Keyboard,
    #[cfg(windows)]
    Awake,
    Application,
    #[cfg(windows)]
    DefaultApps,
    Components,
    About,
}

#[derive(Clone, Copy, PartialEq)]
enum Leave {
    Home,
    Window,
}

pub struct Editor {
    settings: Settings,
    original: Settings,
    tab: Tab,
    recipes: super::recipes::Panel,
    #[cfg(windows)]
    automation: super::automation::Panel,
    #[cfg(windows)]
    default_apps: super::default_apps::Panel,
    #[cfg(windows)]
    typing: super::typing::Panel,
    #[cfg(windows)]
    keyboard: super::keyboard::Panel,
    #[cfg(windows)]
    awake: super::awake::Panel,
    selected: Option<usize>,
    scroll_to_selected: bool,
    message: Option<String>,
    /// Đang hỏi về các thay đổi chưa lưu trước khi rời đi.
    leaving: Option<Leave>,
    saved: Option<Settings>,
    context: TemplateContext,
}

impl Editor {
    pub fn new(settings: Settings, error: Option<String>) -> Self {
        Editor {
            original: settings.clone(),
            tab: Tab::Presets,
            recipes: Default::default(),
            #[cfg(windows)]
            automation: Default::default(),
            #[cfg(windows)]
            default_apps: Default::default(),
            #[cfg(windows)]
            typing: Default::default(),
            #[cfg(windows)]
            keyboard: Default::default(),
            #[cfg(windows)]
            awake: Default::default(),
            selected: (!settings.presets.is_empty()).then_some(0),
            settings,
            scroll_to_selected: false,
            message: error.map(|e| format!("{}\n{e}", t(T::CannotLoadSettings))),
            leaving: None,
            saved: None,
            context: fc_engine::platform::template_context(),
        }
    }

    /// Đang mở trang có chữ của nhiều thứ tiếng: danh sách ngôn ngữ, ví dụ của từng kiểu gõ.
    pub fn lists_languages(&self) -> bool {
        #[cfg(windows)]
        if self.tab == Tab::Typing {
            return true;
        }
        self.tab == Tab::Application
    }

    pub fn take_saved(&mut self) -> Option<Settings> {
        self.saved.take()
    }

    pub fn show_recipes(&mut self) {
        self.tab = Tab::Recipes;
    }

    #[cfg(windows)]
    pub fn show_default_apps(&mut self) {
        self.tab = Tab::DefaultApps;
    }

    #[cfg(windows)]
    pub fn show_automation(&mut self) {
        self.tab = Tab::Automation;
    }

    pub fn show_components(&mut self) {
        self.tab = Tab::Components;
    }

    #[cfg(windows)]
    pub fn show_typing(&mut self) {
        self.tab = Tab::Typing;
    }

    #[cfg(windows)]
    pub fn show_keyboard(&mut self) {
        self.tab = Tab::Keyboard;
    }

    #[cfg(windows)]
    pub fn show_awake(&mut self) {
        self.tab = Tab::Awake;
    }

    pub fn show_about(&mut self) {
        self.tab = Tab::About;
    }

    pub fn show(&mut self, context: &egui::Context, components: &mut super::components::Panel, update: &mut super::update::Notice) -> Next {
        let mut next = Next::Stay;
        let changed = self.settings != self.original;
        if changed && context.input(|i| i.viewport().close_requested()) {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.leaving = Some(Leave::Window);
        }
        if (changed || self.message.is_some()) && context.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            self.save();
        }
        if let Some(leave) = self.leaving {
            next = self.ask(context, leave);
        }
        egui::TopBottomPanel::top("tabs").show(context, |ui| {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Presets, t(T::Presets));
                ui.selectable_value(&mut self.tab, Tab::Recipes, tr("Recipes", "Quy trình"));
                #[cfg(windows)]
                ui.selectable_value(&mut self.tab, Tab::Automation, tr("Watched folders", "Thư mục tự làm việc"));
                #[cfg(windows)]
                ui.selectable_value(&mut self.tab, Tab::Typing, tr("Typing", "Bộ gõ"));
                #[cfg(windows)]
                ui.selectable_value(&mut self.tab, Tab::Keyboard, tr("Keyboard", "Bàn phím"));
                #[cfg(windows)]
                ui.selectable_value(&mut self.tab, Tab::Awake, tr("Keep awake", "Giữ máy thức"));
                ui.selectable_value(&mut self.tab, Tab::Application, t(T::Application));
                #[cfg(windows)]
                ui.selectable_value(&mut self.tab, Tab::DefaultApps, tr("Default apps", "Mở mặc định"));
                ui.selectable_value(&mut self.tab, Tab::Components, fc_capture::tr("Components", "Thành phần"));
                ui.selectable_value(&mut self.tab, Tab::About, tr("About", "Giới thiệu"));
            });
            ui.add_space(4.0);
        });
        egui::TopBottomPanel::bottom("actions").show(context, |ui| {
            ui.add_space(8.0);
            if let Some(message) = &self.message {
                ui.colored_label(FAILURE, message);
            }
            let row = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
            ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button(t(T::Close)).clicked() {
                    if changed { self.leaving = Some(Leave::Home) } else { next = self.leave(Leave::Home) }
                }
                if ui.add_enabled(changed || self.message.is_some(), primary_button(t(T::Save))).clicked() {
                    self.save();
                }
            });
            ui.add_space(8.0);
        });

        match self.tab {
            Tab::Presets => {
                let names: Vec<String> = self.settings.presets.iter().map(|p| p.full_name()).collect();
                egui::SidePanel::left("presets")
                    .default_width(280.0)
                    .min_width(220.0)
                    .show(context, |ui| self.preset_list(ui));
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        match self.selected.and_then(|i| self.settings.presets.get_mut(i)) {
                            Some(preset) => edit_preset(ui, preset, &self.context),
                            None => {
                                ui.weak(t(T::NoPresetSelected));
                            }
                        }
                    });
                });
                let now: Vec<String> = self.settings.presets.iter().map(|p| p.full_name()).collect();
                if let Some((old, new)) = renamed(&names, &now) {
                    follow(&mut self.settings.watches, Work::Preset(old), Work::Preset(new));
                }
            }
            Tab::Recipes => {
                let names: Vec<String> = self.settings.recipes.iter().map(|r| r.name.clone()).collect();
                self.recipes.show(context, &mut self.settings.recipes);
                let now: Vec<String> = self.settings.recipes.iter().map(|r| r.name.clone()).collect();
                if let Some((old, new)) = renamed(&names, &now) {
                    follow(&mut self.settings.watches, Work::Recipe(old), Work::Recipe(new));
                }
            }
            #[cfg(windows)]
            Tab::Automation => {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        // Chừa chỗ cho thanh cuộn.
                        ui.set_max_width(ui.available_width() - 10.0);
                        self.automation.show(ui, &mut self.settings);
                    });
                });
            }
            #[cfg(windows)]
            Tab::Typing | Tab::Keyboard | Tab::Awake => {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        ui.set_max_width(ui.available_width() - 10.0);
                        match self.tab {
                            Tab::Typing => self.typing.show(ui),
                            Tab::Keyboard => self.keyboard.show(ui),
                            _ => self.awake.show(ui),
                        }
                    });
                });
            }
            Tab::About => {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| super::about::show(ui, update, &mut self.settings.check_upgrade));
                });
            }
            Tab::Application => {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.application(ui));
                });
            }
            #[cfg(windows)]
            Tab::DefaultApps => {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| self.default_apps.show(ui));
                });
            }
            Tab::Components => {
                egui::CentralPanel::default().show(context, |ui| {
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| components.show(ui));
                });
            }
        }
        next
    }

    fn leave(&mut self, leave: Leave) -> Next {
        // Ngôn ngữ được xem trước ngay khi chọn: trả lại nếu không lưu.
        lang::set(&self.original.language);
        self.settings = self.original.clone();
        self.leaving = None;
        if leave == Leave::Window { Next::Close } else { Next::Home }
    }

    fn ask(&mut self, context: &egui::Context, leave: Leave) -> Next {
        let mut next = Next::Stay;
        egui::Modal::new("unsaved".into()).show(context, |ui| {
            ui.label(tr("Your changes are not saved.", "Các thay đổi chưa được lưu."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(primary_button(t(T::Save))).clicked() {
                    self.save();
                    self.leaving = None;
                    if self.message.is_none() {
                        next = self.leave(leave);
                    }
                }
                if ui.button(tr("Do not save", "Không lưu")).clicked() {
                    next = self.leave(leave);
                }
                if ui.button(t(T::Cancel)).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.leaving = None;
                }
            });
        });
        next
    }

    fn validate(&self) -> Result<(), String> {
        let mut names = std::collections::HashSet::new();
        for preset in &self.settings.presets {
            if preset.name.trim().is_empty() {
                return Err(t(T::EmptyName).to_owned());
            }
            let name = preset.full_name();
            if !names.insert(name.clone()) {
                return Err(format!("{} {name}", t(T::DuplicateName)));
            }
        }
        #[cfg(windows)]
        super::automation::validate(&self.settings.watches)?;
        super::recipes::validate(&self.settings.recipes)
    }

    fn save(&mut self) {
        let result = self.validate().and_then(|_| self.settings.save().map_err(|e| format!("{e:#}")));
        self.message = result.err();
        if self.message.is_none() {
            self.original = self.settings.clone();
            self.saved = Some(self.settings.clone());
        }
    }

    fn select(&mut self, index: usize) {
        self.selected = Some(index);
        self.scroll_to_selected = true;
    }

    fn insert(&mut self, mut preset: Preset) {
        let base = preset.name.clone();
        let mut number = 2;
        while self.settings.find(&preset.full_name()).is_some() {
            preset.name = format!("{base} ({number})");
            number += 1;
        }
        let index = self.selected.map_or(self.settings.presets.len(), |i| i + 1);
        self.settings.presets.insert(index, preset);
        self.select(index);
    }

    fn preset_list(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(t(T::New)).clicked() {
                let mut preset = Preset::new(t(T::NewPreset), OutputType::Mp4);
                preset.input_types = Category::Video.extensions().iter().map(|e| e.to_string()).collect();
                self.insert(preset);
            }
            let Some(index) = self.selected.filter(|i| *i < self.settings.presets.len()) else { return };
            if ui.button(t(T::Duplicate)).clicked() {
                let mut copy = self.settings.presets[index].clone();
                copy.is_default = false;
                self.insert(copy);
            }
            if ui.button(t(T::Delete)).clicked() {
                self.settings.presets.remove(index);
                let count = self.settings.presets.len();
                self.selected = (count > 0).then(|| index.min(count - 1));
            }
        });
        ui.horizontal_wrapped(|ui| {
            let index = self.selected.unwrap_or(usize::MAX);
            let count = self.settings.presets.len();
            if ui.add_enabled(index > 0 && index < count, egui::Button::new(t(T::MoveUp))).clicked() {
                self.settings.presets.swap(index, index - 1);
                self.select(index - 1);
            }
            if ui.add_enabled(index < count && index + 1 < count, egui::Button::new(t(T::MoveDown))).clicked() {
                self.settings.presets.swap(index, index + 1);
                self.select(index + 1);
            }
        });
        ui.separator();

        egui::TopBottomPanel::bottom("transfer").show_separator_line(true).show_inside(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button(t(T::Import)).clicked() {
                    self.import();
                }
                if ui.button(t(T::Export)).clicked() {
                    if let Some(preset) = self.selected.and_then(|i| self.settings.presets.get(i)) {
                        self.export(vec![preset.clone()]);
                    }
                }
                if ui.button(t(T::ExportAll)).clicked() {
                    self.export(self.settings.presets.clone());
                }
            });
        });

        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let mut folder: &[String] = &[];
            for (index, preset) in self.settings.presets.iter().enumerate() {
                if preset.folders != folder {
                    folder = &preset.folders;
                    if !folder.is_empty() {
                        ui.add_space(4.0);
                        ui.weak(folder.join(" / "));
                    }
                }
                ui.horizontal(|ui| {
                    ui.add_space(if preset.folders.is_empty() { 0.0 } else { 14.0 });
                    let response = ui.selectable_label(self.selected == Some(index), &preset.name);
                    if response.clicked() {
                        self.selected = Some(index);
                    }
                    if self.scroll_to_selected && self.selected == Some(index) {
                        response.scroll_to_me(None);
                    }
                });
            }
            self.scroll_to_selected = false;
        });
    }

    fn import(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("XML", &["xml"]).pick_file() else { return };
        match Settings::load_file(&path) {
            Ok(imported) => {
                for mut preset in imported.presets {
                    preset.is_default = false;
                    self.insert(preset);
                }
                self.message = None;
            }
            Err(error) => self.message = Some(format!("{error:#}")),
        }
    }

    fn export(&mut self, presets: Vec<Preset>) {
        let Some(path) =
            rfd::FileDialog::new().add_filter("XML", &["xml"]).set_file_name("presets.xml").save_file()
        else {
            return;
        };
        let export = Settings { presets, recipes: Vec::new(), pinned: Vec::new(), ..self.settings.clone() };
        self.message = export.save_file(&path).err().map(|e| format!("{e:#}"));
    }

    fn application(&mut self, ui: &mut egui::Ui) {
        let settings = &mut self.settings;
        ui.add_space(6.0);
        egui::Grid::new("application").num_columns(2).spacing([24.0, 12.0]).show(ui, |ui| {
            ui.label(t(T::Language));
            let current = Language::from_code(&settings.language);
            let shown = if settings.language.is_empty() { same_as_system() } else { current.unwrap_or(Language::English).name() };
            egui::ComboBox::from_id_salt("language").height(400.0).selected_text(shown).show_ui(ui, |ui| {
                let languages = lang::ALL.map(|l| (l.code(), l.name()));
                for (code, name) in [("", same_as_system())].into_iter().chain(languages) {
                    if ui.selectable_label(shown == name, name).clicked() {
                        settings.language = code.to_owned();
                        lang::set(code);
                    }
                }
            });
            ui.end_row();

            ui.label(t(T::MaxSimultaneous));
            ui.horizontal(|ui| {
                ui.add(egui::Slider::new(&mut settings.max_simultaneous, 0..=16).custom_formatter(|value, _| {
                    if value == 0.0 { t(T::Automatic).to_owned() } else { format!("{value}") }
                }));
                ui.weak(t(T::MaxSimultaneousHint));
            });
            ui.end_row();

            // Hai cách này chỉ có trên máy có card NVIDIA hoặc AMD.
            if cfg!(windows) {
                ui.label(t(T::HardwareAcceleration));
                let name = |mode| match mode {
                    HardwareAcceleration::Off => t(T::Off),
                    HardwareAcceleration::Cuda => "NVIDIA (NVENC)",
                    HardwareAcceleration::Amf => "AMD (AMF)",
                };
                egui::ComboBox::from_id_salt("hardware").selected_text(name(settings.hardware_acceleration)).show_ui(
                    ui,
                    |ui| {
                        for mode in HardwareAcceleration::ALL {
                            ui.selectable_value(&mut settings.hardware_acceleration, *mode, name(*mode));
                        }
                    },
                )
                .response
                .on_hover_text(t(T::HardwareHint));
                ui.end_row();
            }
        });
        ui.add_space(8.0);
        ui.checkbox(&mut settings.copy_to_clipboard, t(T::CopyToClipboard));
        ui.checkbox(&mut settings.exit_when_finished, t(T::ExitWhenDone));
        ui.add_enabled_ui(settings.exit_when_finished, |ui| {
            ui.horizontal(|ui| {
                ui.add_space(24.0);
                ui.label(t(T::ExitDelay));
                ui.add(egui::Slider::new(&mut settings.exit_delay, 0.0..=10.0).step_by(1.0));
            });
        });
        ui.add_space(12.0);
        if ui.button(t(T::RestoreDefaults)).on_hover_text(t(T::RestoreDefaultsHint)).clicked() {
            for preset in Settings::defaults().presets {
                if settings.find(&preset.full_name()).is_none() {
                    settings.presets.push(preset);
                }
            }
            for recipe in fc_model::Recipe::samples() {
                if fc_model::recipe::find(&settings.recipes, &recipe.name).is_none() {
                    settings.recipes.push(recipe);
                }
            }
        }
        ui.add_space(12.0);
        pinned_tools(ui, settings);
    }
}

/// Chọn những công cụ đứng đầu menu chuột phải.
fn pinned_tools(ui: &mut egui::Ui, settings: &mut Settings) {
    let title = format!("{} ({})", tr("Tools pinned to the top of the menu", "Công cụ ghim lên đầu menu"), settings.pinned_tools().count());
    egui::CollapsingHeader::new(title).id_salt("pinned").show(ui, |ui| {
        ui.weak(tr("They show up only for the files they work with. The first one pinned comes first.", "Chỉ hiện với loại file dùng được. Ghim trước thì đứng trước."));
        egui::Grid::new("pinned").num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
            for (index, tool) in fc_model::tools::available().enumerate() {
                let mut on = settings.pinned.iter().any(|p| p == tool.id);
                if ui.checkbox(&mut on, tool.title()).changed() {
                    settings.pin(tool.id, on);
                }
                if index % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    });
}

fn edit_preset(ui: &mut egui::Ui, preset: &mut Preset, context: &TemplateContext) {
    ui.add_space(6.0);
    egui::Grid::new("identity").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label(t(T::Name));
        if ui.add(egui::TextEdit::singleline(&mut preset.name).desired_width(320.0)).changed() {
            // "/" ngăn cách thư mục trong tên đầy đủ.
            preset.name = preset.name.replace('/', "-");
        }
        ui.end_row();

        ui.label(t(T::Folder));
        let mut folder = preset.folders.join("/");
        let edit = egui::TextEdit::singleline(&mut folder).hint_text(t(T::FolderHint)).desired_width(320.0);
        if ui.add(edit).changed() {
            preset.folders =
                if folder.is_empty() { Vec::new() } else { folder.split('/').map(str::to_owned).collect() };
        }
        ui.end_row();

        ui.label(t(T::OutputFormat));
        let mut output = preset.output();
        egui::ComboBox::from_id_salt("output").height(400.0).selected_text(output.name()).show_ui(ui, |ui| {
            for candidate in OutputType::ALL.iter().filter(|o| o.is_available()) {
                ui.selectable_value(&mut output, *candidate, candidate.name());
            }
        });
        if output != preset.output() {
            preset.set_output(output);
        }
        ui.end_row();
    });

    let custom = preset.get_bool(keys::ENABLE_CUSTOM_COMMAND);
    ui.add_enabled_ui(!custom, |ui| {
        egui::Grid::new("encoding").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| encoding(ui, preset));
    });
    if preset.has(keys::ENABLE_CUSTOM_COMMAND) {
        let mut custom = custom;
        if ui.checkbox(&mut custom, t(T::CustomCommand)).on_hover_text(t(T::CustomCommandHint)).changed() {
            preset.set_bool(keys::ENABLE_CUSTOM_COMMAND, custom);
        }
        if custom {
            let mut command = preset.get(keys::CUSTOM_COMMAND).unwrap_or_default().to_owned();
            let edit = egui::TextEdit::multiline(&mut command)
                .font(egui::TextStyle::Monospace)
                .desired_rows(2)
                .desired_width(f32::INFINITY);
            if ui.add(edit).changed() {
                preset.set(keys::CUSTOM_COMMAND, command.replace(['\r', '\n'], " "));
            }
        }
    }

    ui.separator();
    ui.strong(t(T::InputFormats));
    input_formats(ui, preset);

    ui.separator();
    ui.strong(t(T::FileNameTemplate)).on_hover_text(t(T::TemplateHelp));
    ui.add(egui::TextEdit::singleline(&mut preset.template).desired_width(f32::INFINITY))
        .on_hover_text(t(T::TemplateHelp));
    let extension = preset.input_types.first().map_or("wav", String::as_str);
    let input = format!(r"C:\Music\Artist\Album\Song.{extension}");
    let example =
        paths::expand_template(&preset.template, Path::new(&input), preset.output().extension(), 1, 3, context);
    if paths::is_valid_path(&example) {
        ui.weak(format!("{}: {input}  →  {example}", t(T::Example)));
    } else {
        ui.colored_label(FAILURE, format!("{} {example}", t(T::InvalidTemplate)));
    }

    ui.separator();
    ui.horizontal(|ui| {
        ui.label(t(T::AfterConversion));
        egui::ComboBox::from_id_salt("post_action")
            .width(240.0)
            .selected_text(i18n::post_action(preset.post_action))
            .show_ui(ui, |ui| {
                for action in PostAction::ALL {
                    ui.selectable_value(&mut preset.post_action, *action, i18n::post_action(*action));
                }
            });
    });
    ui.add_space(10.0);
}

fn input_formats(ui: &mut egui::Ui, preset: &mut Preset) {
    for category in Category::KNOWN {
        if !preset.output().accepts(*category) {
            continue;
        }
        ui.horizontal_wrapped(|ui| {
            // Đĩa CD âm thanh chưa được hỗ trợ.
            let extensions = || category.extensions().iter().copied().filter(|e| *e != "cda");
            let enabled = |preset: &Preset, e: &str| preset.input_types.iter().any(|t| t == e);
            let mut all = extensions().all(|e| enabled(preset, e));
            if ui.checkbox(&mut all, egui::RichText::new(i18n::category(*category)).strong()).changed() {
                for extension in extensions() {
                    preset.toggle_input(extension, all);
                }
            }
            for extension in extensions() {
                let selected = enabled(preset, extension);
                if ui.selectable_label(selected, extension).clicked() {
                    preset.toggle_input(extension, !selected);
                }
            }
        });
    }
}

fn slider(ui: &mut egui::Ui, preset: &mut Preset, key: &str, label: T, range: std::ops::RangeInclusive<i32>) {
    if !preset.has(key) {
        return;
    }
    ui.label(t(label));
    let mut value = preset.get_i32(key);
    if ui.add(egui::Slider::new(&mut value, range)).changed() {
        preset.set(key, value.to_string());
    }
    ui.end_row();
}

fn choice(ui: &mut egui::Ui, preset: &mut Preset, key: &str, label: T, options: &[(&str, String)]) {
    if !preset.has(key) {
        return;
    }
    ui.label(t(label));
    let current = preset.get(key).unwrap_or_default().to_owned();
    let text = options.iter().find(|(v, _)| *v == current).map_or(current.clone(), |(_, name)| name.clone());
    egui::ComboBox::from_id_salt(key).width(200.0).selected_text(text).show_ui(ui, |ui| {
        for (value, name) in options {
            if ui.selectable_label(*value == current, name).clicked() {
                preset.set(key, *value);
            }
        }
    });
    ui.end_row();
}

fn scale(ui: &mut egui::Ui, preset: &mut Preset, key: &str) {
    if !preset.has(key) {
        return;
    }
    ui.label(t(T::Scale));
    let mut percent = (preset.get_f32(key) * 100.0).round() as i32;
    if ui.add(egui::Slider::new(&mut percent, 5..=400).suffix("%").logarithmic(true)).changed() {
        let text = format!("{:.2}", percent as f32 / 100.0);
        preset.set(key, text.trim_end_matches('0').trim_end_matches('.'));
    }
    ui.end_row();
}

fn encoding(ui: &mut egui::Ui, preset: &mut Preset) {
    use OutputType::*;

    let output = preset.output();
    slider(ui, preset, keys::IMAGE_QUALITY, T::Quality, 1..=100);
    let video_quality = match output {
        Avi => 0..=30,
        Ogv => 0..=10,
        Webm => 0..=63,
        _ => 0..=51,
    };
    slider(ui, preset, keys::VIDEO_QUALITY, T::Quality, video_quality);

    let speeds = [
        ("UltraFast", "Ultra fast"), ("SuperFast", "Super fast"), ("VeryFast", "Very fast"), ("Faster", "Faster"),
        ("Fast", "Fast"), ("Medium", "Medium"), ("Slow", "Slow"), ("Slower", "Slower"), ("VerySlow", "Very slow"),
    ]
    .map(|(value, name)| (value, name.to_owned()));
    choice(ui, preset, keys::VIDEO_ENCODING_SPEED, T::EncodingSpeed, &speeds);
    if preset.has(keys::VIDEO_ENCODING_SPEED) {
        ui.label("");
        ui.weak(t(T::EncodingSpeedHint));
        ui.end_row();
    }

    let pages: Vec<_> = BOOK_PAGES
        .iter()
        .map(|(name, width, height)| {
            // 91 × 122 mm là màn hình 6 inch.
            let label = name.strip_prefix("Reader").map_or_else(|| (*name).to_owned(), |inches| format!("{} {inches}\"", t(T::ReaderScreen)));
            (*name, format!("{label} ({width} × {height} mm)"))
        })
        .collect();
    choice(ui, preset, keys::BOOK_PAGE_SIZE, T::BookPageSize, &pages);
    slider(ui, preset, keys::BOOK_TEXT_SIZE, T::BookTextSize, 6..=24);

    scale(ui, preset, keys::VIDEO_SCALE);
    scale(ui, preset, keys::IMAGE_SCALE);
    let rotations = [
        ("0", t(T::NoRotation).to_owned()),
        ("90", t(T::RotateLeft).to_owned()),
        ("180", t(T::RotateHalf).to_owned()),
        ("270", t(T::RotateRight).to_owned()),
    ];
    choice(ui, preset, keys::VIDEO_ROTATION, T::Rotation, &rotations);
    choice(ui, preset, keys::IMAGE_ROTATION, T::Rotation, &rotations);
    slider(ui, preset, keys::VIDEO_FPS, T::FramesPerSecond, 1..=50);

    if preset.has(keys::IMAGE_MAXIMUM_SIZE) {
        ui.label(t(T::MaximumSize));
        let mut size = preset.get_i32(keys::IMAGE_MAXIMUM_SIZE);
        if ui.add(egui::DragValue::new(&mut size).range(0..=65535)).changed() {
            preset.set(keys::IMAGE_MAXIMUM_SIZE, size.to_string());
        }
        ui.end_row();
        ui.label("");
        let mut clamp = preset.get_bool(keys::IMAGE_CLAMP_POWER_OF_2);
        if ui.checkbox(&mut clamp, t(T::PowerOfTwo)).changed() {
            preset.set_bool(keys::IMAGE_CLAMP_POWER_OF_2, clamp);
        }
        ui.end_row();
    }

    if preset.has(keys::ENABLE_AUDIO) {
        ui.label(t(T::Audio));
        let mut enabled = preset.get_bool(keys::ENABLE_AUDIO);
        if ui.checkbox(&mut enabled, t(T::EnableAudio)).changed() {
            preset.set_bool(keys::ENABLE_AUDIO, enabled);
        }
        ui.end_row();
        if !enabled {
            return;
        }
    }
    if output == Mp3 {
        let modes = [("Mp3VBR", t(T::Variable).to_owned()), ("Mp3CBR", t(T::Constant).to_owned())];
        choice(ui, preset, keys::AUDIO_ENCODING_MODE, T::Encoding, &modes);
    } else if output == Wav {
        let modes = [("Wav8", "8 bit"), ("Wav16", "16 bit"), ("Wav24", "24 bit"), ("Wav32", "32 bit")]
            .map(|(value, name)| (value, name.to_owned()));
        choice(ui, preset, keys::AUDIO_ENCODING_MODE, T::Encoding, &modes);
    }
    let bitrates: &[&str] = match output {
        Mp3 if preset.get(keys::AUDIO_ENCODING_MODE) == Some("Mp3CBR") => {
            &["64", "96", "128", "160", "192", "224", "256", "320"]
        }
        Mp3 | Avi => &["65", "85", "100", "115", "130", "165", "175", "190", "225", "245"],
        Opus => &["24", "32", "48", "64", "96", "128", "160", "192", "256"],
        Ogg | Ogv | Webm => {
            &["32", "48", "64", "80", "96", "112", "128", "160", "192", "224", "256", "320", "500"]
        }
        _ => &["16", "32", "48", "64", "80", "96", "112", "128", "155", "192", "224", "256", "340", "460"],
    };
    let bitrates: Vec<_> = bitrates.iter().map(|b| (*b, format!("{b} kbit/s"))).collect();
    choice(ui, preset, keys::AUDIO_BITRATE, T::Bitrate, &bitrates);
    let channels = [
        ("0", t(T::SameAsInput).to_owned()),
        ("1", t(T::Mono).to_owned()),
        ("2", t(T::Stereo).to_owned()),
    ];
    choice(ui, preset, keys::AUDIO_CHANNEL_COUNT, T::Channels, &channels);
}
