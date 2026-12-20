use crate::{
    inventory::{self, App, Kind},
    platform,
};
use eframe::egui::{self, Color32, RichText, Sense};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
        mpsc::{self, Receiver},
    },
    thread,
};

macro_rules! tx {
    ($self:expr, $cn:literal, $en:literal) => {
        if $self.chinese { $cn } else { $en }
    };
}

#[derive(Copy, Clone, Eq, PartialEq)]
enum Filter {
    All,
    Removable,
    Protected,
}
#[derive(Copy, Clone, Eq, PartialEq)]
enum Sort {
    Name,
    Size,
    Date,
}

#[derive(Default)]
struct ResultSummary {
    removed: usize,
    pending: usize,
    error: Option<String>,
    leftovers: Vec<(String, PathBuf)>,
}

enum Event {
    Scan(Vec<App>),
    Size(PathBuf, Option<u64>),
    Result(ResultSummary),
    Cleanup { moved: usize, failed: Vec<String> },
}

pub struct LastTrace {
    chinese: bool,
    hostname: String,
    brand: Option<egui::TextureHandle>,
    apps: Vec<App>,
    selected: HashSet<PathBuf>,
    expanded: Option<PathBuf>,
    icons: HashMap<PathBuf, Option<egui::TextureHandle>>,
    dates: HashMap<PathBuf, String>,
    query: String,
    filter: Filter,
    sort: Sort,
    descending: bool,
    rx: Option<Receiver<Event>>,
    scanning: bool,
    size_scan: bool,
    working: bool,
    cancel: Arc<AtomicBool>,
    confirmation: Option<Vec<App>>,
    results: Option<ResultSummary>,
    residual_selected: HashSet<PathBuf>,
    notice: String,
}

impl LastTrace {
    pub fn new(context: &egui::Context) -> Self {
        let chinese = platform::chinese();
        context.set_visuals(egui::Visuals::light());
        context.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.visuals.widgets.active.bg_fill = Color32::from_rgb(215, 231, 251);
            style.visuals.selection.bg_fill = Color32::from_rgb(214, 229, 253);
            style.visuals.panel_fill = Color32::from_rgb(247, 250, 255);
        });
        if let Ok(data) = std::fs::read("/System/Library/Fonts/PingFang.ttc")
            .or_else(|_| std::fs::read("/System/Library/Fonts/STHeiti Light.ttc"))
        {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "system-cjk".into(),
                Arc::new(egui::FontData::from_owned(data)),
            );
            for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
                fonts
                    .families
                    .entry(family)
                    .or_default()
                    .push("system-cjk".into());
            }
            context.set_fonts(fonts);
        }
        let mut lasttrace = Self {
            chinese,
            hostname: platform::computer_name()
                .unwrap_or_else(|| if chinese { "本机" } else { "This Mac" }.into()),
            brand: eframe::icon_data::from_png_bytes(include_bytes!("../assets/LastTrace.png"))
                .ok()
                .map(|icon| {
                    context.load_texture(
                        "LastTrace",
                        egui::ColorImage::from_rgba_unmultiplied(
                            [icon.width as usize, icon.height as usize],
                            &icon.rgba,
                        ),
                        Default::default(),
                    )
                }),
            apps: Vec::new(),
            selected: HashSet::new(),
            expanded: None,
            icons: HashMap::new(),
            dates: HashMap::new(),
            query: String::new(),
            filter: Filter::All,
            sort: Sort::Name,
            descending: false,
            rx: None,
            scanning: false,
            size_scan: false,
            working: false,
            cancel: Arc::new(AtomicBool::new(false)),
            confirmation: None,
            results: None,
            residual_selected: HashSet::new(),
            notice: String::new(),
        };
        lasttrace.refresh(context);
        lasttrace
    }

    fn refresh(&mut self, context: &egui::Context) {
        if self.working || self.scanning {
            return;
        }
        self.scanning = true;
        self.size_scan = true;
        let (sender, receiver) = mpsc::channel();
        self.rx = Some(receiver);
        let context = context.clone();
        thread::spawn(move || {
            let apps = platform::scan();
            if sender.send(Event::Scan(apps.clone())).is_err() {
                return;
            }
            context.request_repaint();
            for app in apps {
                let size = inventory::logical_size(&app.path, 180_000);
                if sender.send(Event::Size(app.path, size)).is_err() {
                    return;
                }
                context.request_repaint();
            }
            drop(sender);
            context.request_repaint();
        });
    }

    fn poll(&mut self, context: &egui::Context) {
        let mut disconnected = false;
        let events: Vec<_> = self.rx.as_ref().map_or_else(Vec::new, |rx| {
            let mut events = Vec::new();
            for _ in 0..64 {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            events
        });
        for event in events {
            match event {
                Event::Scan(apps) => {
                    self.apps = apps;
                    self.icons.clear();
                    self.dates.clear();
                    self.selected
                        .retain(|p| self.apps.iter().any(|a| a.path == *p && eligible(a)));
                    self.scanning = false;
                }
                Event::Size(path, size) => {
                    if let Some(app) = self.apps.iter_mut().find(|app| app.path == path) {
                        app.size = size;
                    }
                }
                Event::Result(result) => {
                    self.working = false;
                    self.scanning = false;
                    self.size_scan = false;
                    self.selected.clear();
                    self.expanded = None;
                    self.residual_selected.clear();
                    self.results = Some(result);
                }
                Event::Cleanup { moved, failed } => {
                    self.working = false;
                    self.notice = format!(
                        "{} {moved}. {}",
                        tx!(self, "已移至废纸篓：", "Moved to Trash:"),
                        failed.join(" · ")
                    );
                }
            }
        }
        if disconnected {
            self.rx = None;
            if self.working {
                self.working = false;
                self.notice = tx!(
                    self,
                    "操作未返回结果，请刷新核对。",
                    "Operation returned no result. Refresh to verify."
                )
                .into();
            }
            if self.scanning {
                self.scanning = false;
                self.notice = tx!(
                    self,
                    "扫描未返回结果，请重试。",
                    "Scan returned no result. Try again."
                )
                .into();
            }
            self.size_scan = false;
        } else if self.working || self.scanning || self.size_scan {
            context.request_repaint_after(std::time::Duration::from_millis(150));
        }
    }

    fn uninstall(&mut self, queue: Vec<App>, context: &egui::Context) {
        let (sender, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.size_scan = false;
        self.working = true;
        self.cancel.store(false, AtomicOrdering::Relaxed);
        let cancel = Arc::clone(&self.cancel);
        let context = context.clone();
        thread::spawn(move || {
            let mut result = ResultSummary {
                pending: queue.len(),
                ..Default::default()
            };
            let mut removed_ids = HashSet::new();
            for app in queue {
                if cancel.load(AtomicOrdering::Relaxed) {
                    break;
                }
                result.pending -= 1;
                match platform::trash_app(&app) {
                    Ok(()) => {
                        result.removed += 1;
                        removed_ids.insert(app.bundle_id);
                    }
                    Err(error) => {
                        result.error = Some(format!("{}: {error}", app.name));
                        break;
                    }
                }
            }
            if let (Some(installed), Some(home)) = (platform::live_bundle_ids(), platform::home()) {
                for id in removed_ids.difference(&installed) {
                    result.leftovers.extend(
                        inventory::residual_candidates(&home, id)
                            .into_iter()
                            .map(|path| (id.clone(), path)),
                    );
                }
                result.leftovers.sort_by(|a, b| a.1.cmp(&b.1));
            }
            let _ = sender.send(Event::Result(result));
            context.request_repaint();
        });
    }

    fn cleanup(&mut self, chosen: Vec<(String, PathBuf)>, context: &egui::Context) {
        let (sender, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.working = true;
        self.size_scan = false;
        let context = context.clone();
        thread::spawn(move || {
            let mut moved = 0;
            let mut failed = Vec::new();
            for (id, path) in chosen {
                match platform::trash_residual(&id, &path) {
                    Ok(()) => moved += 1,
                    Err(error) => failed.push(format!("{}: {error}", path.display())),
                }
            }
            let _ = sender.send(Event::Cleanup { moved, failed });
            context.request_repaint();
        });
    }

    fn matching(&self) -> Vec<App> {
        let query = self.query.trim().to_lowercase();
        let mut apps: Vec<_> = self
            .apps
            .iter()
            .filter(|app| {
                (match self.filter {
                    Filter::All => true,
                    Filter::Removable => eligible(app),
                    Filter::Protected => app.kind == Kind::Protected,
                }) && (query.is_empty()
                    || [&app.name, &app.bundle_id, &app.version]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&query)))
            })
            .cloned()
            .collect();
        let rev = self.descending;
        apps.sort_by(|a, b| {
            match self.sort {
                Sort::Name => {
                    let order = a.name.to_lowercase().cmp(&b.name.to_lowercase());
                    if rev { order.reverse() } else { order }
                }
                Sort::Size => compare_known(&a.size, &b.size, rev),
                Sort::Date => compare_known(&a.created, &b.created, rev),
            }
            .then_with(|| a.path.cmp(&b.path))
        });
        apps
    }

    fn sort_header(&mut self, ui: &mut egui::Ui, name: &str, key: Sort, width: f32) {
        let suffix = if self.sort != key {
            ""
        } else if self.descending {
            " ↓"
        } else {
            " ↑"
        };
        if ui
            .add_sized(
                [width, 24.0],
                egui::Button::new(format!("{name}{suffix}")).frame(false),
            )
            .clicked()
        {
            if self.sort == key {
                self.descending = !self.descending;
            } else {
                self.sort = key;
                self.descending = key != Sort::Name;
            }
        }
    }

    fn draw_app(&mut self, ui: &mut egui::Ui, app: &App, name_width: f32, ctx: &egui::Context) {
        let mut checked = self.selected.contains(&app.path);
        let active = eligible(app) && !self.working;
        let tint = if checked {
            Color32::from_rgb(224, 236, 254)
        } else {
            Color32::WHITE
        };
        let expanded = self.expanded.as_ref() == Some(&app.path);
        egui::Frame::new().fill(tint).inner_margin(egui::Margin::symmetric(8, 5)).corner_radius(8).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let fixed_width = (name_width - 12.0).max(230.0);
                ui.allocate_ui_with_layout(egui::vec2(fixed_width, 40.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.add_enabled(active, egui::Checkbox::without_text(&mut checked)).changed() {
                        if checked { self.selected.insert(app.path.clone()); }
                        else { self.selected.remove(&app.path); }
                    }
                    let icon = self.icons.entry(app.path.clone()).or_insert_with(|| {
                        let bytes = platform::icon_png(&app.path)
                            .or_else(|| app.icon.as_deref().and_then(|p| std::fs::read(p).ok()))?;
                        let image = image::load_from_memory(&bytes).ok()?.thumbnail(48, 48).to_rgba8();
                        let color = egui::ColorImage::from_rgba_unmultiplied([image.width() as usize, image.height() as usize], image.as_raw());
                        Some(ctx.load_texture(app.bundle_id.as_str(), color, Default::default()))
                    });
                    if let Some(texture) = icon {
                        ui.image((texture.id(), egui::vec2(32.0, 32.0)));
                    } else {
                        ui.add_sized([32.0, 32.0], egui::Label::new(RichText::new("◆").color(Color32::from_rgb(65, 122, 198))));
                    }
                    let remaining = ui.available_width().max(120.0);
                    ui.allocate_ui_with_layout(egui::vec2(remaining, 39.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        if ui.add(egui::Label::new(RichText::new(&app.name).strong().size(14.0)).truncate().sense(Sense::click())).on_hover_text(app.path.display().to_string()).clicked() {
                            self.toggle_expanded(app);
                        }
                        ui.add(egui::Label::new(RichText::new(format!("{} · {}", app.bundle_id, app.version)).weak().size(12.0)).truncate());
                    });
                });
                let kind = match app.kind {
                    Kind::Desktop => tx!(self, "普通", "App"),
                    Kind::Store => tx!(self, "商店", "Store"),
                    Kind::Protected => tx!(self, "系统", "System"),
                };
                ui.add_sized([58.0, 28.0], egui::Label::new(kind));
                let status = if app.kind == Kind::Protected { tx!(self, "受保护", "Protected") }
                    else if app.running { tx!(self, "正在运行", "Running") }
                    else { tx!(self, "可卸载", "Removable") };
                ui.add_sized([94.0, 28.0], egui::Label::new(RichText::new(status).color(if active { Color32::from_rgb(31, 106, 87) } else { Color32::from_rgb(70, 87, 115) })));
                ui.add_sized([95.0, 28.0], egui::Label::new(size_label(app.size)))
                    .on_hover_text(tx!(self, "应用包内文件的逻辑大小，不等于可释放空间。", "Logical size within the application bundle, not guaranteed reclaimed space."));
                let date = self.dates.entry(app.path.clone()).or_insert_with(|| app.created.and_then(platform::date).unwrap_or_else(|| "—".into()));
                ui.add_sized([101.0, 28.0], egui::Label::new(date.as_str())).on_hover_text(tx!(self, "应用包创建日期，仅作为安装日期参考。", "Bundle creation date; a reference, not a verified installation date."));
                if ui.button(if expanded { "▴" } else { "▾" }).clicked() {
                    self.toggle_expanded(app);
                }
            });
        });
        if expanded {
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(232, 240, 253))
                .corner_radius(8)
                .inner_margin(egui::Margin::same(11))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.label(app.path.display().to_string());
                    ui.horizontal(|ui| {
                        if ui
                            .button(tx!(self, "在访达中显示", "Show in Finder"))
                            .clicked()
                        {
                            if let Err(error) = platform::reveal(&app.path) {
                                self.notice = error;
                            }
                        }
                        if ui
                            .add_enabled(
                                active,
                                egui::Button::new(tx!(self, "卸载…", "Uninstall…")),
                            )
                            .clicked()
                        {
                            self.confirmation = Some(vec![app.clone()]);
                        }
                        if app.running {
                            ui.label(tx!(
                                self,
                                "请先退出应用再卸载。",
                                "Quit the app before uninstalling."
                            ));
                        }
                    });
                });
            ui.add_space(4.0);
        }
    }

    fn toggle_expanded(&mut self, app: &App) {
        self.expanded = if self.expanded.as_ref() == Some(&app.path) {
            None
        } else {
            Some(app.path.clone())
        };
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if let Some(queue) = self.confirmation.take() {
            let mut action = 0;
            let response = egui::Modal::new(egui::Id::new("confirm")).show(ctx, |ui| {
                ui.set_min_width(410.0);
                ui.heading(tx!(self, "确认卸载", "Review uninstall"));
                ui.label(tx!(
                    self,
                    "只将以下应用移至废纸篓。应用数据会在下一步单独确认。",
                    "Only these apps will move to Trash; app data is reviewed separately."
                ));
                egui::ScrollArea::vertical()
                    .max_height(230.0)
                    .show(ui, |ui| {
                        for app in &queue {
                            ui.label(&app.name)
                                .on_hover_text(app.path.display().to_string());
                        }
                    });
                ui.horizontal(|ui| {
                    if ui.button(tx!(self, "取消", "Cancel")).clicked() {
                        action = 1;
                    }
                    if ui
                        .button(tx!(self, "移至废纸篓", "Move to Trash"))
                        .clicked()
                    {
                        action = 2;
                    }
                });
            });
            if action == 2 {
                self.uninstall(queue, ctx);
            } else if action == 0 && !response.should_close() {
                self.confirmation = Some(queue);
            }
        }
        if let Some(results) = self.results.take() {
            let mut action = 0;
            let response = egui::Modal::new(egui::Id::new("result")).show(ctx, |ui| {
                ui.set_min_width(465.0);
                ui.heading(tx!(self, "卸载结果", "Uninstall results"));
                ui.label(format!("{} {}   {} {}", tx!(self, "已移至废纸篓：", "In Trash:"), results.removed, tx!(self, "未开始：", "Not started:"), results.pending));
                if let Some(error) = results.error.as_deref() { ui.colored_label(Color32::DARK_RED, error); }
                if !results.leftovers.is_empty() {
                    ui.label(tx!(self, "可选残留（默认不选）。配置、缓存或本地数据可能保存在这里。", "Optional leftovers (unchecked by default). These may include settings or local app data."));
                    egui::ScrollArea::vertical().max_height(245.0).show(ui, |ui| {
                        for (_, path) in &results.leftovers {
                            let mut selected = self.residual_selected.contains(path);
                            if ui.checkbox(&mut selected, path.display().to_string()).changed() {
                                if selected { self.residual_selected.insert(path.clone()); }
                                else { self.residual_selected.remove(path); }
                            }
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui.button(tx!(self, "保留残留并关闭", "Keep leftovers and close")).clicked() { action = 1; }
                    if ui.add_enabled(!self.residual_selected.is_empty(), egui::Button::new(tx!(self, "移走选中的残留", "Trash selected leftovers"))).clicked() { action = 2; }
                });
            });
            if action == 2 {
                let chosen = results
                    .leftovers
                    .into_iter()
                    .filter(|(_, path)| self.residual_selected.contains(path))
                    .collect();
                self.cleanup(chosen, ctx);
            } else if action == 1 || response.should_close() {
                self.refresh(ctx);
            } else {
                self.results = Some(results);
            }
        }
    }
}

impl eframe::App for LastTrace {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh(ctx);
        }
        egui::SidePanel::left("navigation")
            .exact_width(175.0)
            .show(ctx, |ui| {
                let area = ui.max_rect();
                let mut gradient = egui::Mesh::default();
                gradient.colored_vertex(area.left_top(), Color32::from_rgb(13, 43, 93));
                gradient.colored_vertex(area.right_top(), Color32::from_rgb(20, 65, 131));
                gradient.colored_vertex(area.right_bottom(), Color32::from_rgb(43, 124, 217));
                gradient.colored_vertex(area.left_bottom(), Color32::from_rgb(17, 63, 125));
                gradient.add_triangle(0, 1, 2);
                gradient.add_triangle(0, 2, 3);
                ui.painter().add(egui::Shape::mesh(gradient));
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    if let Some(icon) = &self.brand {
                        ui.image((icon.id(), egui::vec2(28.0, 28.0)));
                    }
                    ui.label(
                        RichText::new("LastTrace")
                            .strong()
                            .size(20.0)
                            .color(Color32::WHITE),
                    );
                });
                ui.add_space(24.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(47, 96, 164))
                    .corner_radius(8)
                    .inner_margin(9)
                    .show(ui, |ui| {
                        ui.set_min_width(145.0);
                        ui.label(
                            RichText::new(tx!(self, "应用卸载", "Uninstall apps"))
                                .strong()
                                .color(Color32::WHITE),
                        );
                    });
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(13.0);
                    ui.add_sized(
                        [ui.available_width(), 20.0],
                        egui::Label::new(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .color(Color32::from_rgb(213, 229, 253))
                                .size(14.0),
                        )
                        .halign(egui::Align::Center),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new(&self.hostname).strong().color(Color32::WHITE),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&self.hostname);
                });
            });
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.heading(tx!(self, "应用卸载", "Uninstall apps"));
                ui.label(format!(
                    "{} {}",
                    self.apps.len(),
                    tx!(self, "个应用", "apps")
                ));
                let total = self
                    .apps
                    .iter()
                    .filter_map(|a| a.size)
                    .fold(0u64, u64::saturating_add);
                if total != 0 {
                    ui.label(
                        RichText::new(size_label(Some(total)))
                            .color(Color32::from_rgb(28, 86, 167)),
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!self.scanning && !self.working, egui::Button::new("↻"))
                        .on_hover_text(tx!(self, "刷新", "Refresh"))
                        .clicked()
                    {
                        self.refresh(ctx);
                    }
                    let search = ui.add(
                        egui::TextEdit::singleline(&mut self.query)
                            .id_salt("search")
                            .hint_text(tx!(self, "搜索应用", "Find an app"))
                            .desired_width(175.0),
                    );
                    if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::F)) {
                        search.request_focus();
                    }
                });
            });
            ui.horizontal(|ui| {
                for (filter, label) in [
                    (Filter::All, tx!(self, "全部", "All")),
                    (Filter::Removable, tx!(self, "可直接卸载", "Removable")),
                    (Filter::Protected, tx!(self, "不可卸载", "Protected")),
                ] {
                    if ui.selectable_label(self.filter == filter, label).clicked() {
                        self.filter = filter;
                    }
                }
                if self.scanning || self.size_scan {
                    ui.spinner();
                }
            });
            let apps = self.matching();
            let name_width = (ui.available_width() - 390.0).max(260.0);
            ui.horizontal(|ui| {
                let eligible_apps: Vec<_> = apps.iter().filter(|app| eligible(app)).collect();
                let mut all = !eligible_apps.is_empty()
                    && eligible_apps
                        .iter()
                        .all(|a| self.selected.contains(&a.path));
                if ui
                    .add_enabled(
                        !self.working && !eligible_apps.is_empty(),
                        egui::Checkbox::without_text(&mut all),
                    )
                    .changed()
                {
                    for app in eligible_apps {
                        if all {
                            self.selected.insert(app.path.clone());
                        } else {
                            self.selected.remove(&app.path);
                        }
                    }
                }
                self.sort_header(
                    ui,
                    tx!(self, "名称", "Name"),
                    Sort::Name,
                    (name_width - 42.0).max(210.0),
                );
                ui.add_sized([52.0, 24.0], egui::Label::new(tx!(self, "类型", "Type")));
                ui.add_sized([93.0, 24.0], egui::Label::new(tx!(self, "状态", "Status")));
                self.sort_header(ui, tx!(self, "估算大小", "Size"), Sort::Size, 91.0);
                self.sort_header(ui, tx!(self, "安装日期", "Install date"), Sort::Date, 101.0);
            });
            if !self.notice.is_empty() {
                ui.label(&self.notice);
            }
            let table_height = (ui.available_height() - 53.0).max(100.0);
            egui::ScrollArea::vertical()
                .max_height(table_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // Invisible rows reserve exact space without resolving icons.
                    for app in &apps {
                        if self.expanded.as_ref() == Some(&app.path)
                            || ui.is_rect_visible(egui::Rect::from_min_size(
                                ui.next_widget_position(),
                                egui::vec2(ui.available_width(), 54.0),
                            ))
                        {
                            ui.push_id(&app.path, |ui| self.draw_app(ui, app, name_width, ctx));
                        } else {
                            let _ = ui.allocate_space(egui::vec2(ui.available_width(), 50.0));
                        }
                    }
                    if apps.is_empty() && !self.scanning {
                        ui.label(tx!(self, "未找到匹配的应用。", "No matching apps."));
                    }
                });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(format!(
                    "{} {}",
                    tx!(self, "已选择", "Selected:"),
                    self.selected.len()
                ));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.working {
                        if ui
                            .button(tx!(self, "停止后续卸载", "Stop remaining uninstalls"))
                            .clicked()
                        {
                            self.cancel.store(true, AtomicOrdering::Relaxed);
                        }
                        ui.spinner();
                    } else if ui
                        .add_enabled(
                            !self.selected.is_empty(),
                            egui::Button::new(
                                RichText::new(tx!(self, "卸载所选应用…", "Uninstall selected…"))
                                    .strong(),
                            ),
                        )
                        .clicked()
                    {
                        let queue: Vec<_> = self
                            .apps
                            .iter()
                            .filter(|app| self.selected.contains(&app.path) && eligible(app))
                            .cloned()
                            .collect();
                        if !queue.is_empty() {
                            self.confirmation = Some(queue);
                        }
                    }
                });
            });
        });
        self.dialogs(ctx);
    }
}

fn eligible(app: &App) -> bool {
    app.kind != Kind::Protected && !app.running
}

fn compare_known<T: Ord>(a: &Option<T>, b: &Option<T>, descending: bool) -> Ordering {
    match (a, b) {
        (Some(a), Some(b)) => {
            if descending {
                b.cmp(a)
            } else {
                a.cmp(b)
            }
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn size_label(bytes: Option<u64>) -> String {
    let Some(bytes) = bytes else {
        return "—".into();
    };
    match bytes {
        n if n >= 1024 * 1024 * 1024 => format!("{:.2} GiB", n as f64 / (1024.0 * 1024.0 * 1024.0)),
        n if n >= 1024 * 1024 => format!("{:.1} MiB", n as f64 / (1024.0 * 1024.0)),
        n if n >= 1024 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}
