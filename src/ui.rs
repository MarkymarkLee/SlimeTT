//! The Settings window and the first-run setup, and the small widgets they share.
use crate::{App, asr, audio, blob, config, engine::Cmd, llm, macos, theme, vocab};
use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Sense, Stroke, vec2};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

pub const SETTINGS_SIZE: [f32; 2] = [800.0, 580.0];
pub const SETUP_SIZE: [f32; 2] = [620.0, 620.0];
const SETUP_STEPS: usize = 4;

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    General,
    Languages,
    Model,
    Cleanup,
    Vocabulary,
    Permissions,
}

const PAGES: [(Page, &str, &str); 6] = [
    (
        Page::General,
        "General",
        "Hotkeys, microphone and where the popup appears.",
    ),
    (
        Page::Languages,
        "Languages",
        "SlimeTT only writes in the languages you list here.",
    ),
    (
        Page::Model,
        "Speech model",
        "Runs on this Mac. Nothing you say leaves it.",
    ),
    (
        Page::Cleanup,
        "Cleanup",
        "An optional pass over the text after you stop talking.",
    ),
    (
        Page::Vocabulary,
        "Vocabulary",
        "Names and terms SlimeTT should spell your way.",
    ),
    (
        Page::Permissions,
        "Permissions",
        "What macOS has to allow, and where your files are.",
    ),
];

impl Page {
    /// For the `STT_SHOT_VIEW` layout check.
    pub fn named(s: &str) -> Option<Page> {
        PAGES
            .iter()
            .find(|p| p.1.to_lowercase().starts_with(&s.to_lowercase()))
            .map(|p| p.0)
    }
}

// ---- type ----------------------------------------------------------------------------------------------------

static UI_FONTS: AtomicBool = AtomicBool::new(false);

/// Helvetica Neue in three weights for these windows (the popup keeps egui's own face). `cjk` is the fallback
/// for Chinese and symbols.
pub fn install_fonts(ctx: &egui::Context, cjk: Option<&[u8]>) {
    use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
    let Ok(bytes) = std::fs::read("/System/Library/Fonts/HelveticaNeue.ttc") else {
        return log::warn!("Helvetica Neue not found; Settings uses the default font");
    };
    for (name, index) in [("ui", 0), ("ui-medium", 10), ("ui-bold", 1)] {
        let family = |priority| InsertFontFamily {
            family: FontFamily::Name(name.into()),
            priority,
        };
        let mut data = egui::FontData::from_owned(bytes.clone());
        data.index = index;
        ctx.add_font(FontInsert::new(name, data, vec![family(FontPriority::Highest)]));
        if let Some(cjk) = cjk {
            let data = egui::FontData::from_owned(cjk.to_vec());
            ctx.add_font(FontInsert::new(
                &format!("{name}-cjk"),
                data,
                vec![family(FontPriority::Lowest)],
            ));
        }
    }
    UI_FONTS.store(true, Ordering::Relaxed);
}

fn face(name: &str, size: f32) -> FontId {
    if UI_FONTS.load(Ordering::Relaxed) {
        FontId::new(size, FontFamily::Name(name.into()))
    } else {
        FontId::proportional(size)
    }
}
fn f(size: f32) -> FontId {
    face("ui", size)
}
fn fm(size: f32) -> FontId {
    face("ui-medium", size)
}
fn fb(size: f32) -> FontId {
    face("ui-bold", size)
}
fn sub(s: impl Into<String>) -> RichText {
    RichText::new(s).font(f(12.5)).color(theme::SUBTEXT)
}

fn style(ui: &mut egui::Ui) {
    use egui::TextStyle::*;
    let st = ui.style_mut();
    st.interaction.selectable_labels = false;
    st.spacing.item_spacing = vec2(8.0, 8.0);
    st.spacing.button_padding = vec2(12.0, 6.0);
    st.spacing.interact_size.y = 30.0;
    for (ts, font) in [
        (Body, f(14.0)),
        (Button, fm(13.0)),
        (Small, f(12.0)),
        (Heading, fb(22.0)),
    ] {
        st.text_styles.insert(ts, font);
    }
    let w = &mut st.visuals.widgets;
    for s in [
        &mut w.noninteractive,
        &mut w.inactive,
        &mut w.hovered,
        &mut w.active,
        &mut w.open,
    ] {
        s.corner_radius = egui::CornerRadius::same(8);
    }
}

// ---- widgets -------------------------------------------------------------------------------------------------

fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(theme::MANTLE)
        .stroke(Stroke::new(1.0, theme::SURFACE0))
        .corner_radius(12)
        .inner_margin(egui::Margin::symmetric(16, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui)
        })
        .inner
}

/// Hairline between two rows of a card.
fn sep(ui: &mut egui::Ui) {
    let r = ui.allocate_space(vec2(ui.available_width(), 1.0)).1;
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1.0, theme::SURFACE0));
}

/// One setting: what it is on the left, its control on the right, both centred on the row.
/// The row's height is fixed from the text before anything is placed, so the centring can't drift.
fn row(ui: &mut egui::Ui, title: &str, desc: &str, right: impl FnOnce(&mut egui::Ui)) {
    let w = ui.available_width();
    let wrap = w * 0.5; // the widest controls take 240pt of the other half
    let head = ui.painter().layout(title.into(), fm(14.0), theme::TEXT, wrap);
    let note = (!desc.is_empty()).then(|| ui.painter().layout(desc.into(), f(12.5), theme::SUBTEXT, wrap));
    let text_h = head.size().y + note.as_ref().map_or(0.0, |g| g.size().y + 3.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w, (text_h + 24.0).max(52.0)), Sense::hover());
    let mut at = egui::pos2(rect.left(), rect.center().y - text_h / 2.0);
    let head_h = head.size().y;
    ui.painter().galley(at, head, theme::TEXT);
    at.y += head_h + 3.0;
    if let Some(g) = note {
        ui.painter().galley(at, g, theme::SUBTEXT);
    }
    let side = egui::UiBuilder::new()
        .max_rect(rect)
        .layout(egui::Layout::right_to_left(egui::Align::Center));
    // a child that doesn't report back: the row's space is already taken, and `scope_builder` would move the
    // parent's cursor up to wherever the control happens to end
    right(&mut ui.new_child(side));
}

/// Text on a rounded shape, exactly as big as the text plus `pad`. `colors` = [text, fill].
fn tag(ui: &mut egui::Ui, text: &str, font: FontId, colors: [Color32; 2], edge: Stroke, pad: egui::Vec2, round: f32) {
    let g = ui.painter().layout_no_wrap(text.into(), font, colors[0]);
    let (r, _) = ui.allocate_exact_size(g.size() + pad * 2.0, Sense::hover());
    ui.painter().rect_filled(r, round, colors[1]);
    ui.painter().rect_stroke(r, round, edge, egui::StrokeKind::Inside);
    ui.painter().galley(r.min + pad, g, colors[0]);
}

fn toggle(ui: &mut egui::Ui, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(38.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let how = ui.ctx().animate_bool_responsive(resp.id, *on);
    ui.painter()
        .rect_filled(rect, 11.0, theme::SURFACE1.lerp_to_gamma(theme::BLUE, how));
    let x = egui::lerp((rect.left() + 11.0)..=(rect.right() - 11.0), how);
    let knob = theme::TEXT.lerp_to_gamma(theme::CRUST, how);
    ui.painter().circle_filled(egui::pos2(x, rect.center().y), 8.0, knob);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A small set of exclusive choices, drawn as one joined control.
fn segmented(ui: &mut egui::Ui, value: &mut String, options: &[(&str, &str)]) {
    egui::Frame::new()
        .fill(theme::CRUST)
        .corner_radius(9)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                // callers sit in a right-to-left row, so lay the options out in reverse
                for (key, label) in options.iter().rev() {
                    let on = value == key;
                    let text =
                        RichText::new(*label)
                            .font(fm(12.5))
                            .color(if on { theme::TEXT } else { theme::SUBTEXT });
                    let fill = if on { theme::SURFACE1 } else { Color32::TRANSPARENT };
                    let b = egui::Button::new(text).fill(fill).stroke(Stroke::NONE).corner_radius(7);
                    if ui.add(b).clicked() {
                        *value = key.to_string();
                    }
                }
            });
        });
}

fn pill(ui: &mut egui::Ui, text: &str, fg: Color32, bg: Color32) {
    tag(ui, text, fm(11.5), [fg, bg], Stroke::NONE, vec2(8.0, 3.0), 99.0);
}

/// Coloured dot and a word: a state, not a control.
fn state(ui: &mut egui::Ui, text: &str, color: Color32) {
    ui.label(RichText::new(text).font(fm(12.5)).color(color));
    let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 4.0, color);
}

fn primary(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).font(fm(13.5)).color(theme::CRUST))
        .fill(theme::BLUE)
        .stroke(Stroke::NONE)
        .corner_radius(8)
        .min_size(vec2(0.0, 34.0))
}

fn keycap(ui: &mut egui::Ui, name: &str) {
    let edge = Stroke::new(1.0, theme::SURFACE1);
    tag(
        ui,
        name,
        fm(12.5),
        [theme::TEXT, theme::SURFACE0],
        edge,
        vec2(9.0, 5.0),
        6.0,
    );
}

/// "RightOption" -> "Right Option", "Ctrl+Alt+Space" -> "Ctrl + Alt + Space".
fn pretty_hotkey(raw: &str) -> String {
    let mut out = String::new();
    for c in raw.chars() {
        if c == '+' {
            out.push_str(" + ");
        } else {
            if c.is_uppercase() && out.chars().last().is_some_and(char::is_lowercase) {
                out.push(' ');
            }
            out.push(c);
        }
    }
    out
}

fn size_label(mb: u32) -> String {
    if mb >= 1000 {
        format!("{:.1} GB", mb as f32 / 1000.0)
    } else {
        format!("{mb} MB")
    }
}

fn title(ui: &mut egui::Ui, head: &str, lead: &str) {
    ui.label(RichText::new(head).font(fb(24.0)).color(theme::TEXT));
    ui.add_space(-2.0);
    ui.label(RichText::new(lead).font(f(13.5)).color(theme::SUBTEXT));
    ui.add_space(12.0);
}

// ---- windows -------------------------------------------------------------------------------------------------

impl App {
    pub(crate) fn settings_window(&mut self, ctx: egui::Context) {
        let before = self.settings.clone();
        let mut open = true;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("settings"),
            egui::ViewportBuilder::default()
                .with_title("SlimeTT Settings")
                .with_inner_size(SETTINGS_SIZE)
                .with_resizable(false),
            |root, _| {
                self.settings_page(root);
                if root.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                }
            },
        );
        if let Some(r) = self.capturing.as_ref().and_then(|c| c.1.try_recv().ok()) {
            let slot = self.capturing.take().unwrap().0;
            if let Some(name) = r {
                *(if slot == 0 {
                    &mut self.settings.hotkey
                } else {
                    &mut self.settings.hotkey2
                }) = name;
            }
            self.install_hotkey(ctx.clone()); // re-arm (also when cancelled)
        }
        if !open {
            self.show_settings = false;
            if self.capturing.take().is_some() {
                self.install_hotkey(ctx.clone());
            }
        }
        self.apply_settings(&before, ctx);
    }

    pub(crate) fn setup_window(&mut self, ctx: egui::Context) {
        let before = self.settings.clone();
        let mut open = true;
        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of("onboarding"),
            egui::ViewportBuilder::default()
                .with_title("Welcome to SlimeTT")
                .with_inner_size(SETUP_SIZE)
                .with_resizable(false),
            |root, _| {
                self.setup_page(root);
                if root.ctx().input(|i| i.viewport().close_requested()) {
                    open = false;
                }
            },
        );
        ctx.request_repaint_after(Duration::from_millis(100)); // permission changes made in System Settings, the slime
        if !self.show_onboarding || !open {
            // however setup ends (finished, or the window closed half way), it counts as done: the engine
            // only loads a speech model after that, and without one dictation silently hears nothing
            self.show_onboarding = false;
            self.onboard_step = 0;
            self.settings.onboarded = true;
        }
        self.apply_settings(&before, ctx);
    }

    /// Save and act on whatever the window just changed.
    fn apply_settings(&mut self, before: &config::Settings, ctx: egui::Context) {
        if self.settings == *before {
            return;
        }
        self.settings.save();
        self.engine.send(Cmd::Reload(Box::new(self.settings.clone()))).ok();
        if (&self.settings.hotkey, &self.settings.hotkey2) != (&before.hotkey, &before.hotkey2) {
            self.install_hotkey(ctx);
        }
        if llm::endpoint(&self.settings) != llm::endpoint(before) {
            self.llm_models.clear();
            self.models_url.clear();
            self.llm_ok = false;
            self.last_health = Instant::now() - Duration::from_secs(60);
        }
    }

    // ---- Settings ------------------------------------------------------------------------------------------

    pub(crate) fn settings_page(&mut self, root: &mut egui::Ui) {
        self.refresh_lists();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BASE))
            .show(root, |ui| {
                style(ui);
                let (side, main) = {
                    let full = ui.max_rect();
                    full.split_left_right_at_x(full.left() + 196.0)
                };
                ui.painter().rect_filled(side, 0.0, theme::MANTLE);
                ui.painter()
                    .vline(side.right(), side.y_range(), Stroke::new(1.0, theme::SURFACE0));
                let inner = |r: egui::Rect, x: f32, y: f32| egui::UiBuilder::new().max_rect(r.shrink2(vec2(x, y)));
                ui.scope_builder(inner(side, 12.0, 18.0), |ui| self.sidebar(ui));
                ui.scope_builder(inner(main, 0.0, 0.0), |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        // the margin is inside the scroll area, so the scroll bar sits at the window edge
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(28, 24))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let (_, head, lead) = PAGES.iter().find(|p| p.0 == self.page).expect("listed");
                                title(ui, head, lead);
                                match self.page {
                                    Page::General => self.page_general(ui),
                                    Page::Languages => self.lang_picker(ui),
                                    Page::Model => self.model_picker(ui),
                                    Page::Cleanup => self.page_cleanup(ui),
                                    Page::Vocabulary => self.page_vocabulary(ui),
                                    Page::Permissions => self.page_permissions(ui),
                                }
                            });
                    });
                });
            });
    }

    /// Microphones and the cleanup server's models, fetched off the UI thread.
    fn refresh_lists(&mut self) {
        if let Some(Ok((url, ids))) = self.models_rx.as_ref().map(|rx| rx.try_recv()) {
            self.models_rx = None;
            if url == self.settings.llm_url {
                self.llm_models = ids;
            }
        }
        if self.settings.llm_backend == "custom"
            && self.llm_ok
            && self.models_rx.is_none()
            && self.models_url != self.settings.llm_url
        {
            let (tx, rx) = mpsc::channel();
            let url = self.settings.llm_url.clone();
            std::thread::spawn(move || {
                let ids = llm::models(&url);
                tx.send((url, ids)).ok();
            });
            self.models_rx = Some(rx);
            self.models_url = self.settings.llm_url.clone();
        }
        if self.input_devices.is_empty() {
            self.input_devices = audio::devices();
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = 4.0;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            blob::show(ui, &mut self.slime_tex, 26.0, 0.0, blob::Mood::Idle);
            ui.add_space(2.0);
            ui.label(RichText::new("SlimeTT").font(fb(17.0)).color(theme::TEXT));
        });
        ui.add_space(14.0);
        for (page, label, _) in PAGES {
            let on = self.page == page;
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
            let bg = match (on, resp.hovered()) {
                (true, _) => theme::SURFACE0,
                (false, true) => theme::SURFACE0.gamma_multiply(0.5),
                _ => Color32::TRANSPARENT,
            };
            ui.painter().rect_filled(rect, 8.0, bg);
            ui.painter().text(
                rect.left_center() + vec2(12.0, 0.0),
                egui::Align2::LEFT_CENTER,
                label,
                if on { fm(13.5) } else { f(13.5) },
                if on { theme::TEXT } else { theme::SUBTEXT },
            );
            if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                self.page = page;
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                let (text, color) = if !self.error.is_empty() {
                    ("Needs attention", theme::RED)
                } else if !self.status.is_empty() {
                    ("Getting the model", theme::PEACH)
                } else {
                    ("Ready to dictate", theme::GREEN)
                };
                let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, color);
                ui.label(RichText::new(text).font(f(12.0)).color(theme::SUBTEXT));
            });
        });
    }

    fn hotkey_control(&mut self, ui: &mut egui::Ui, slot: usize) {
        if self.capturing.as_ref().is_some_and(|c| c.0 == slot) {
            ui.label(
                RichText::new("Press a key, or tap a modifier. Esc cancels.")
                    .font(f(12.5))
                    .color(theme::BLUE),
            );
            return;
        }
        let cur = if slot == 0 {
            self.settings.hotkey.clone()
        } else {
            self.settings.hotkey2.clone()
        };
        let change = ui.add_enabled(
            self.capturing.is_none(),
            egui::Button::new(if cur.is_empty() { "Set" } else { "Change" }),
        );
        if change.clicked() {
            self._hotkey_handles.clear(); // so the tap being recorded doesn't start dictation
            let (tx, rx) = mpsc::channel();
            let ctx = ui.ctx().clone();
            let handle = macos::capture_hotkey(move |r| {
                tx.send(r).ok();
                ctx.request_repaint();
            });
            self.capturing = Some((slot, rx, handle));
        }
        if slot == 1 && !cur.is_empty() && ui.button("Remove").clicked() {
            self.settings.hotkey2.clear();
        }
        if cur.is_empty() {
            ui.label(sub("None"));
        } else {
            keycap(ui, &pretty_hotkey(&cur));
        }
    }

    fn page_general(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            row(ui, "Dictation hotkey", "Tap to start. Tap again to paste.", |ui| {
                self.hotkey_control(ui, 0)
            });
            sep(ui);
            row(ui, "Second hotkey", "Optional. Works the same way.", |ui| {
                self.hotkey_control(ui, 1)
            });
        });
        ui.add_space(14.0);
        let s = &mut self.settings;
        card(ui, |ui| {
            let mic = "System default skips Bluetooth mics, which drop your audio to call quality.";
            row(ui, "Microphone", mic, |ui| {
                let shown = if s.input_device.is_empty() {
                    "System default"
                } else {
                    &s.input_device
                };
                egui::ComboBox::from_id_salt("mic")
                    .width(220.0)
                    .selected_text(shown.to_string())
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut s.input_device, String::new(), "System default");
                        for d in &self.input_devices {
                            ui.selectable_value(&mut s.input_device, d.clone(), d);
                        }
                    });
            });
            sep(ui);
            row(ui, "Popup position", "Where the transcript appears on screen.", |ui| {
                segmented(ui, &mut s.popup_position, &[("bottom", "Bottom"), ("top", "Top")]);
            });
            sep(ui);
            row(
                ui,
                "Sound effects",
                "A soft click when recording starts and stops.",
                |ui| {
                    toggle(ui, &mut s.sounds);
                },
            );
        });
    }

    /// The chosen languages in order, and the rest to add. Shared by Settings and setup.
    fn lang_picker(&mut self, ui: &mut egui::Ui) {
        let keys = &mut self.settings.languages;
        let chosen = asr::chosen(keys);
        if chosen.len() != keys.len() {
            *keys = chosen.iter().map(|l| l.key.to_string()).collect(); // drop unknown keys, never empty
        }
        let (n, mut main, mut remove) = (keys.len(), None, None);
        card(ui, |ui| {
            for (i, l) in chosen.iter().enumerate() {
                if i > 0 {
                    sep(ui);
                }
                let note = if i == 0 {
                    "Assumed when it isn't clear which one you're speaking."
                } else {
                    ""
                };
                row(ui, l.label, note, |ui| {
                    if n > 1 && ui.button("Remove").clicked() {
                        remove = Some(i);
                    }
                    if i == 0 {
                        pill(ui, "Main", theme::CRUST, theme::BLUE);
                    } else if ui.button("Make main").clicked() {
                        main = Some(i);
                    }
                });
            }
        });
        if let Some(i) = main {
            let k = keys.remove(i);
            keys.insert(0, k);
        } else if let Some(i) = remove {
            keys.remove(i);
        }
        ui.add_space(16.0);
        ui.label(RichText::new("Add a language").font(fm(13.0)).color(theme::SUBTEXT));
        ui.add_space(6.0);
        let rest: Vec<_> = asr::LANGUAGES
            .iter()
            .filter(|l| !keys.iter().any(|k| k == l.key))
            .collect();
        ui.horizontal_wrapped(|ui| {
            for l in rest {
                let b = egui::Button::new(RichText::new(l.label).font(f(13.0)).color(theme::TEXT))
                    .fill(theme::SURFACE0)
                    .stroke(Stroke::NONE)
                    .corner_radius(99);
                if ui.add(b).clicked() {
                    keys.push(l.key.to_string());
                }
            }
        });
        ui.add_space(10.0);
        ui.label(sub(
            "Keep the list short: with fewer languages to choose from, SlimeTT guesses wrong less often.",
        ));
    }

    /// One selectable card per model. Shared by Settings and setup.
    fn model_picker(&mut self, ui: &mut egui::Ui) {
        for m in asr::CATALOG {
            let on = self.settings.asr_model == m.key;
            let edge = if on {
                Stroke::new(1.5, theme::BLUE)
            } else {
                Stroke::new(1.0, theme::SURFACE0)
            };
            let resp = egui::Frame::new()
                .fill(theme::MANTLE)
                .stroke(edge)
                .corner_radius(12)
                .inner_margin(egui::Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        let ring = if on { theme::BLUE } else { theme::SURFACE2 };
                        ui.painter().circle_stroke(r.center(), 8.0, Stroke::new(1.5, ring));
                        if on {
                            ui.painter().circle_filled(r.center(), 4.5, theme::BLUE);
                        }
                        ui.add_space(4.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(m.name).font(fm(15.0)).color(theme::TEXT));
                                if m.key == asr::DEFAULT_MODEL {
                                    pill(ui, "Recommended", theme::CRUST, theme::GREEN);
                                }
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if asr::model_path(m).exists() {
                                        state(ui, "Downloaded", theme::GREEN);
                                    } else {
                                        ui.label(sub(format!("{} download", size_label(m.mb))));
                                    }
                                });
                            });
                            ui.label(sub(m.blurb));
                        });
                    });
                })
                .response
                .interact(Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                self.settings.asr_model = m.key.into();
            }
            ui.add_space(2.0);
        }
        self.engine_note(ui);
    }

    /// Download progress or a loading problem, when there is one.
    fn engine_note(&mut self, ui: &mut egui::Ui) {
        let (text, color) = match (self.error.is_empty(), self.status.is_empty()) {
            (false, _) => (&self.error, theme::RED),
            (true, false) => (&self.status, theme::BLUE),
            _ => return,
        };
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            if color == theme::BLUE {
                ui.add(egui::Spinner::new().size(14.0).color(theme::BLUE));
            }
            ui.label(RichText::new(text).font(fm(13.0)).color(color));
        });
    }

    fn page_cleanup(&mut self, ui: &mut egui::Ui) {
        let (ok, s) = (self.llm_ok, &mut self.settings);
        let provider = llm::provider(&s.llm_backend);
        let hosted = !provider.url.is_empty();
        card(ui, |ui| {
            let what = "Fixes punctuation, applies spoken corrections like “eight, no wait, nine”, and writes numbers as digits.";
            row(ui, "Clean up after dictation", what, |ui| {
                toggle(ui, &mut s.llm_enabled);
            });
            if s.llm_enabled {
                sep(ui);
                let why = match (ok, hosted) {
                    (true, _) => "",
                    (false, true) => "Add your API key below. Until then your words are pasted as spoken.",
                    _ => "The server isn't answering. Until it does, your words are pasted as spoken.",
                };
                row(ui, "Status", why, |ui| {
                    if ok {
                        state(ui, if hosted { "Ready" } else { "Connected" }, theme::GREEN);
                    } else {
                        state(ui, "Not available", theme::RED);
                    }
                });
            }
        });
        if !s.llm_enabled {
            return;
        }
        ui.add_space(14.0);
        card(ui, |ui| {
            row(
                ui,
                "Provider",
                "A server on your own machine, or a hosted service with your API key.",
                |ui| {
                    egui::ComboBox::from_id_salt("provider")
                        .width(240.0)
                        .selected_text(provider.label)
                        .show_ui(ui, |ui| {
                            for p in llm::PROVIDERS {
                                if ui.selectable_label(s.llm_backend == p.key, p.label).clicked()
                                    && s.llm_backend != p.key
                                {
                                    s.llm_backend = p.key.into();
                                    (s.llm_key, s.llm_hosted_model) = Default::default(); // they belong to the old provider
                                }
                            }
                        });
                },
            );
            sep(ui);
            if hosted {
                row(
                    ui,
                    "API key",
                    "From your account with the provider. Kept in SlimeTT's settings file on this Mac.",
                    |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut s.llm_key)
                                .password(true)
                                .hint_text("Paste your key")
                                .desired_width(240.0),
                        );
                    },
                );
                sep(ui);
                row(ui, "Model", "Leave empty for a small, fast one.", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut s.llm_hosted_model)
                            .hint_text(provider.model)
                            .desired_width(240.0),
                    );
                });
            } else {
                row(
                    ui,
                    "Server address",
                    "Any OpenAI-compatible server: Ollama, oMLX, LM Studio…",
                    |ui| {
                        ui.add(egui::TextEdit::singleline(&mut s.llm_url).desired_width(240.0));
                    },
                );
                sep(ui);
                row(ui, "Model", "Listed by the server once it is connected.", |ui| {
                    egui::ComboBox::from_id_salt("llm")
                        .width(240.0)
                        .selected_text(s.llm_model.clone())
                        .show_ui(ui, |ui| {
                            for m in &self.llm_models {
                                ui.selectable_value(&mut s.llm_model, m.clone(), m);
                            }
                        });
                });
            }
            sep(ui);
            row(
                ui,
                "Polish wording",
                "Also tightens rambling phrasing. This can change your words.",
                |ui| {
                    toggle(ui, &mut s.polish);
                },
            );
        });
        if hosted {
            ui.add_space(10.0);
            ui.label(sub(format!(
                "With {0}, the text you dictate is sent to {0} to be cleaned up. Your voice never leaves this Mac.",
                provider.label
            )));
        }
    }

    fn page_vocabulary(&mut self, ui: &mut egui::Ui) {
        ui.label(sub(
            "When you fix a word in the popup, SlimeTT counts it here and starts applying it once it looks like a \
             real mishearing. Rows marked “maybe” aren't applied yet. Leave the left side empty to just teach a name.",
        ));
        ui.add_space(10.0);
        let before = self.vocab.clone();
        const W: f32 = 140.0;
        let arrow = |ui: &mut egui::Ui| ui.label(RichText::new("→").font(f(14.0)).color(theme::OVERLAY));
        card(ui, |ui| {
            let mut remove = None;
            for (i, e) in self.vocab.entries.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.set_min_height(40.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut e.heard)
                            .hint_text("heard")
                            .desired_width(W),
                    );
                    arrow(ui);
                    ui.add(
                        egui::TextEdit::singleline(&mut e.write)
                            .hint_text("write")
                            .desired_width(W),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("✕").on_hover_text("Remove").clicked() {
                            remove = Some(i);
                        }
                        if e.pending {
                            if ui.button("Keep").on_hover_text("Start applying it now").clicked() {
                                e.pending = false;
                            }
                            ui.label(sub(format!("maybe, seen {}×", e.seen)));
                        }
                    });
                });
                sep(ui);
            }
            if let Some(i) = remove {
                self.vocab.entries.remove(i);
            }
            let ((h, w), mut add) = (&mut self.vocab_new, false);
            ui.horizontal(|ui| {
                ui.set_min_height(40.0);
                ui.add(egui::TextEdit::singleline(h).hint_text("heard").desired_width(W));
                arrow(ui);
                ui.add(egui::TextEdit::singleline(w).hint_text("write").desired_width(W));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    add = ui.add_enabled(!w.trim().is_empty(), primary("Add")).clicked();
                });
            });
            if add {
                let (h, w) = std::mem::take(&mut self.vocab_new);
                self.vocab.entries.push(vocab::Entry {
                    heard: h.trim().into(),
                    write: w.trim().into(),
                    ..Default::default()
                });
            }
        });
        if self.vocab != before {
            self.vocab.save();
        }
    }

    /// Microphone and Accessibility, each with its state or the button that fixes it.
    fn permission_rows(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            row(
                ui,
                "Microphone",
                "So SlimeTT can hear you while you dictate.",
                |ui| match macos::mic_status() {
                    macos::Mic::Granted => state(ui, "Allowed", theme::GREEN),
                    macos::Mic::NotAsked => {
                        if ui.add(primary("Allow")).clicked() {
                            macos::request_mic();
                        }
                    }
                    macos::Mic::Denied => {
                        if ui.button("Open System Settings").clicked() {
                            macos::open_microphone_settings();
                        }
                    }
                },
            );
            sep(ui);
            let why = "So the hotkey works in every app and the text lands at your cursor. SlimeTT restarts once after you allow it.";
            row(ui, "Accessibility", why, |ui| {
                if macos::accessibility_trusted() {
                    state(ui, "Allowed", theme::GREEN);
                } else if ui.add(primary("Allow")).clicked() {
                    macos::prompt_accessibility();
                }
            });
        });
    }

    fn page_permissions(&mut self, ui: &mut egui::Ui) {
        self.permission_rows(ui);
        ui.add_space(14.0);
        card(ui, |ui| {
            let dir = config::app_dir();
            row(
                ui,
                "Your files",
                "Settings, vocabulary and downloaded speech models.",
                |ui| {
                    if ui.button("Show in Finder").clicked() {
                        std::process::Command::new("/usr/bin/open").arg(&dir).spawn().ok();
                    }
                },
            );
        });
    }

    // ---- first-run setup -----------------------------------------------------------------------------------

    pub(crate) fn setup_page(&mut self, root: &mut egui::Ui) {
        let ready = macos::accessibility_trusted() && macos::mic_status() == macos::Mic::Granted;
        // someone already set up only comes back here for a missing permission
        let returning = self.settings.onboarded && self.onboard_step == 0;
        let last = returning || self.onboard_step == SETUP_STEPS - 1;
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BASE)
                    .inner_margin(egui::Margin::symmetric(36, 28)),
            )
            .show(root, |ui| {
                style(ui);
                if !returning {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for i in 0..SETUP_STEPS {
                            let (r, _) = ui.allocate_exact_size(vec2(34.0, 4.0), Sense::hover());
                            let c = if i <= self.onboard_step {
                                theme::BLUE
                            } else {
                                theme::SURFACE1
                            };
                            ui.painter().rect_filled(r, 2.0, c);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(sub(format!("Step {} of {SETUP_STEPS}", self.onboard_step + 1)));
                        });
                    });
                    ui.add_space(18.0);
                }
                let body = ui.available_height() - 52.0; // the buttons stay at the bottom
                egui::ScrollArea::vertical()
                    .max_height(body)
                    .min_scrolled_height(body)
                    .show(ui, |ui| {
                        ui.set_min_height(body);
                        ui.set_width(ui.available_width());
                        match self.onboard_step {
                            0 => {
                                let t = self.t0.elapsed().as_secs_f32();
                                blob::show(ui, &mut self.slime_tex, 64.0, t, blob::Mood::Talking);
                                ui.add_space(10.0);
                                let lead = "Tap a key, talk, tap again. Your words are typed wherever your cursor is, \
                                            and everything runs on this Mac.";
                                title(ui, "Welcome to SlimeTT", lead);
                                ui.add_space(4.0);
                                self.permission_rows(ui);
                            }
                            1 => {
                                title(
                                    ui,
                                    "What do you speak?",
                                    "Pick every language you dictate in, the one you use most first.",
                                );
                                self.lang_picker(ui);
                            }
                            2 => {
                                title(
                                    ui,
                                    "Pick a speech model",
                                    "It runs on this Mac. You can switch later in Settings.",
                                );
                                self.model_picker(ui);
                            }
                            _ => {
                                title(ui, "You're set", "Here is everything you need to remember.");
                                let hotkey = pretty_hotkey(&self.settings.hotkey);
                                card(ui, |ui| {
                                    row(
                                        ui,
                                        "Start and stop",
                                        "Tap once to start. Tap again, or press Enter, to paste.",
                                        |ui| keycap(ui, &hotkey),
                                    );
                                    sep(ui);
                                    row(ui, "Cancel", "Closes the popup. Nothing is pasted.", |ui| {
                                        keycap(ui, "Esc")
                                    });
                                    sep(ui);
                                    row(ui, "Settings", "Click the slime in the menu bar.", |_| {});
                                });
                                if self.error.is_empty() && self.status.is_empty() {
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("The speech model is ready.")
                                                .font(fm(13.0))
                                                .color(theme::GREEN),
                                        );
                                    });
                                } else {
                                    self.engine_note(ui);
                                }
                            }
                        }
                    });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if self.onboard_step > 0 && ui.add(egui::Button::new("Back").min_size(vec2(0.0, 34.0))).clicked() {
                        self.onboard_step -= 1;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let label = if last { "Start dictating" } else { "Continue" };
                        let go = self.onboard_step > 0 || ready;
                        let mut next = ui.add_enabled(go, primary(label)).clicked();
                        if !go
                            && ui
                                .add(egui::Button::new("Skip for now").min_size(vec2(0.0, 34.0)))
                                .clicked()
                        {
                            next = true;
                        }
                        if next && last {
                            self.show_onboarding = false;
                            self.onboard_step = 0;
                        } else if next {
                            self.onboard_step += 1;
                            // the model is chosen: let the engine fetch it while the last page is read
                            self.settings.onboarded |= self.onboard_step == SETUP_STEPS - 1;
                        }
                    });
                });
            });
    }
}
