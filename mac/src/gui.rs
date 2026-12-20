use crate::{
    action_style::action_button,
    button_light,
    inventory::{self, App, Kind},
    platform,
    table::{self, Cell, Columns},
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
        Self::new_with_scan(context, true)
    }

    fn new_with_scan(context: &egui::Context, start_scan: bool) -> Self {
        let chinese = platform::chinese();
        context.set_visuals(egui::Visuals::light());
        context.style_mut(|style| {
            style.spacing.item_spacing = egui::vec2(10.0, 8.0);
            style.animation_time = 0.14;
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
        if start_scan {
            lasttrace.refresh(context);
        }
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
                    Filter::Protected => !eligible(app),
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

    fn sort_header(
        &mut self,
        ui: &mut egui::Ui,
        rect: egui::Rect,
        name: &str,
        key: Sort,
        align: egui::Align,
    ) {
        let suffix = if self.sort != key {
            ""
        } else if self.descending {
            " ↓"
        } else {
            " ↑"
        };
        let content = egui::Label::new(
            RichText::new(format!("{name}{suffix}"))
                .size(12.0)
                .strong()
                .color(Color32::from_rgb(48, 66, 95)),
        )
        .truncate()
        .halign(align)
        .sense(Sense::click());
        let mut label_rect = table::region(rect, 7.0, 3.0);
        if align == egui::Align::Min {
            label_rect.min.x = (rect.left() + 40.0).min(label_rect.right());
        }
        if table::place_label(ui, label_rect, content, align).clicked() {
            if self.sort == key {
                self.descending = !self.descending;
            } else {
                self.sort = key;
                self.descending = key != Sort::Name;
            }
        }
    }

    fn table_header(&mut self, ui: &mut egui::Ui, cols: Columns, apps: &[App]) {
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(cols.width(), table::HEADER_HEIGHT),
            Sense::hover(),
        );
        ui.painter()
            .rect_filled(rect, 6, Color32::from_rgb(229, 238, 251));
        let available: Vec<_> = apps.iter().filter(|app| eligible(app)).collect();
        let mut all =
            !available.is_empty() && available.iter().all(|a| self.selected.contains(&a.path));
        let check = egui::Rect::from_center_size(
            cols.cell(rect, Cell::Check).center(),
            egui::vec2(18.0, 18.0),
        );
        let mut check_ui = ui.new_child(egui::UiBuilder::new().max_rect(check).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ));
        if check_ui
            .add_enabled(
                !self.working && !self.scanning && !available.is_empty(),
                egui::Checkbox::without_text(&mut all),
            )
            .on_hover_text(tx!(
                self,
                "选择当前列表中可移除的应用",
                "Select eligible apps in this view"
            ))
            .changed()
        {
            for app in available {
                if all {
                    self.selected.insert(app.path.clone());
                } else {
                    self.selected.remove(&app.path);
                }
            }
        }
        use egui::Align::{Center, Min};
        self.sort_header(
            ui,
            cols.cell(rect, Cell::Name),
            tx!(self, "名称", "Name"),
            Sort::Name,
            Min,
        );
        for (col, title) in [
            (Cell::Kind, tx!(self, "类型", "Type")),
            (Cell::Status, tx!(self, "状态", "Status")),
        ] {
            table::label(
                ui,
                cols.cell(rect, col),
                RichText::new(title)
                    .size(12.0)
                    .strong()
                    .color(Color32::from_rgb(48, 66, 95)),
                Center,
            );
        }
        self.sort_header(
            ui,
            cols.cell(rect, Cell::Size),
            tx!(self, "估算大小", "Size"),
            Sort::Size,
            Center,
        );
        self.sort_header(
            ui,
            cols.cell(rect, Cell::Date),
            tx!(self, "参考日期", "Date estimate"),
            Sort::Date,
            Center,
        );
    }

    fn draw_app(
        &mut self,
        ui: &mut egui::Ui,
        app: &App,
        cols: Columns,
        ctx: &egui::Context,
        index: usize,
    ) {
        let (row, response) =
            ui.allocate_exact_size(egui::vec2(cols.width(), table::ROW_HEIGHT), Sense::hover());
        let expanded = self.expanded.as_ref() == Some(&app.path);
        if !expanded && !ui.is_rect_visible(row) {
            return;
        }
        let mut checked = self.selected.contains(&app.path);
        let active = eligible(app) && !self.working && !self.scanning;
        let tint = if checked {
            Color32::from_rgb(216, 232, 253)
        } else if response.hovered() {
            Color32::from_rgb(234, 243, 254)
        } else if index.is_multiple_of(2) {
            Color32::WHITE
        } else {
            Color32::from_rgb(248, 251, 255)
        };
        ui.painter().rect_filled(row, 0, tint);
        ui.painter().hline(
            row.x_range(),
            row.bottom(),
            egui::Stroke::new(1.0, Color32::from_rgb(225, 234, 247)),
        );
        let check = egui::Rect::from_center_size(
            cols.cell(row, Cell::Check).center(),
            egui::vec2(18.0, 18.0),
        );
        let mut check_ui = ui.new_child(egui::UiBuilder::new().max_rect(check).layout(
            egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
        ));
        if check_ui
            .add_enabled(active, egui::Checkbox::without_text(&mut checked))
            .changed()
        {
            if checked {
                self.selected.insert(app.path.clone());
            } else {
                self.selected.remove(&app.path);
            }
        }
        let n = cols.cell(row, Cell::Name);
        let icon_rect = egui::Rect::from_center_size(
            egui::pos2(n.left() + 20.0, n.center().y),
            egui::vec2(30.0, 30.0),
        );
        let icon = self.icons.entry(app.path.clone()).or_insert_with(|| {
            let bytes = platform::icon_png(&app.path)
                .or_else(|| app.icon.as_deref().and_then(|p| std::fs::read(p).ok()))?;
            let image = image::load_from_memory(&bytes)
                .ok()?
                .thumbnail(48, 48)
                .to_rgba8();
            let color = egui::ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.as_raw(),
            );
            Some(ctx.load_texture(app.path.to_string_lossy(), color, Default::default()))
        });
        if let Some(texture) = icon {
            ui.painter().image(
                texture.id(),
                icon_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            ui.painter()
                .rect_filled(icon_rect, 7, Color32::from_rgb(223, 235, 252));
            ui.painter().rect_stroke(
                icon_rect.shrink(8.0),
                2,
                egui::Stroke::new(1.4, Color32::from_rgb(52, 102, 172)),
                egui::StrokeKind::Inside,
            );
        }
        let text_x = (n.left() + 40.0).min(n.right());
        let text_end = (n.right() - 7.0).max(text_x);
        let name_area = egui::Rect::from_min_max(
            egui::pos2(text_x, row.top() + 5.0),
            egui::pos2(text_end, row.top() + 25.0),
        );
        let info_area = egui::Rect::from_min_max(
            egui::pos2(text_x, row.top() + 25.0),
            egui::pos2(text_end, row.bottom() - 5.0),
        );
        let label_clicked = table::place_label(
            ui,
            name_area,
            egui::Label::new(
                RichText::new(&app.name)
                    .strong()
                    .size(14.0)
                    .color(Color32::from_rgb(25, 40, 65)),
            )
            .sense(Sense::click()),
            egui::Align::Min,
        )
        .on_hover_text(&app.name)
        .clicked();
        table::label(
            ui,
            info_area,
            RichText::new(match (app.version.trim(), self.chinese) {
                ("" | "—", _) => app.bundle_id.clone(),
                (version, true) => format!("{} · 版本 {}", app.bundle_id, version),
                (version, false) => format!("{} · v{}", app.bundle_id, version),
            })
            .size(11.5)
            .color(Color32::from_rgb(76, 96, 128)),
            egui::Align::Min,
        )
        .on_hover_text(app.path.display().to_string());
        let kind = match app.kind {
            Kind::Desktop => tx!(self, "普通", "App"),
            Kind::Store => tx!(self, "商店", "Store"),
            Kind::Protected => tx!(self, "系统", "System"),
        };
        let (status, color) = if app.kind == Kind::Protected {
            (
                tx!(self, "受保护", "Protected"),
                Color32::from_rgb(72, 89, 118),
            )
        } else if app.running {
            (
                tx!(self, "正在运行", "Running"),
                Color32::from_rgb(34, 86, 157),
            )
        } else {
            (
                tx!(self, "可移除", "Removable"),
                Color32::from_rgb(26, 107, 83),
            )
        };
        table::label(
            ui,
            cols.cell(row, Cell::Kind),
            RichText::new(kind).size(12.0),
            egui::Align::Center,
        );
        table::label(
            ui,
            cols.cell(row, Cell::Status),
            RichText::new(status).size(12.0).color(color),
            egui::Align::Center,
        );
        table::label(
            ui,
            cols.cell(row, Cell::Size),
            RichText::new(size_label(app.size)).size(12.0),
            egui::Align::Center,
        )
        .on_hover_text(tx!(
            self,
            "应用包内文件的逻辑大小，不等于可释放空间。",
            "Logical size within the bundle, not guaranteed reclaimed space."
        ));
        let date = self.dates.entry(app.path.clone()).or_insert_with(|| {
            app.created
                .and_then(platform::date)
                .unwrap_or_else(|| "—".into())
        });
        table::label(
            ui,
            cols.cell(row, Cell::Date),
            RichText::new(date.as_str()).size(12.0),
            egui::Align::Center,
        )
        .on_hover_text(tx!(
            self,
            "根据应用包创建时间估算，不是确切安装日期。",
            "Estimated from bundle creation, not a verified install date."
        ));
        let more = egui::Rect::from_center_size(
            cols.cell(row, Cell::More).center(),
            egui::vec2(25.0, 25.0),
        );
        let arrow = ui.interact(more, ui.id().with("disclosure"), Sense::click());
        if arrow.hovered() {
            ui.painter()
                .rect_filled(more, 6, Color32::from_rgb(214, 230, 252));
        }
        let c = more.center();
        let dy = if expanded { -2.3 } else { 2.3 };
        ui.painter().add(egui::Shape::line(
            vec![
                c + egui::vec2(-4.4, -dy),
                c + egui::vec2(0.0, dy),
                c + egui::vec2(4.4, -dy),
            ],
            egui::Stroke::new(1.5, Color32::from_rgb(52, 82, 128)),
        ));
        button_light::decorate(ui, &arrow);
        let arrow = arrow.on_hover_text(if expanded {
            tx!(self, "收起详情", "Hide details")
        } else {
            tx!(self, "展开详情", "Show details")
        });
        if label_clicked || arrow.clicked() {
            self.toggle_expanded(app);
        }

        if expanded {
            ui.add_space(8.);
            egui::Frame::new()
                .fill(Color32::from_rgb(241, 247, 255))
                .corner_radius(10)
                .inner_margin(egui::Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 5.;
                    ui.set_min_width((cols.width() - 28.0).max(0.0));
                    let date = self.dates.get(&app.path).map(String::as_str).unwrap_or("—");
                    ui.label(
                        RichText::new(format!("{}{}", tx!(self, "安装：", "Installed: "), date))
                            .small()
                            .color(Color32::from_rgb(70, 88, 119)),
                    )
                    .on_hover_text(tx!(
                        self,
                        "根据应用包创建时间估算，不是确切安装日期。",
                        "Estimated from bundle creation, not a verified install date."
                    ));
                    let path = app.path.display().to_string();
                    ui.add(
                        egui::Label::new(
                            RichText::new(&path)
                                .small()
                                .color(Color32::from_rgb(70, 88, 119)),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&path);
                    ui.add_space(8.);
                    ui.horizontal_wrapped(|ui| {
                        if action_button(ui, tx!(self, "卸载…", "Uninstall…"), active, true)
                            .clicked()
                        {
                            self.confirmation = Some(vec![app.clone()]);
                        }
                        if action_button(ui, tx!(self, "复制路径", "Copy path"), true, false)
                            .clicked()
                        {
                            ctx.copy_text(path.clone());
                        }
                        if action_button(ui, tx!(self, "打开目录", "Open folder"), true, false)
                            .on_hover_text(tx!(
                                self,
                                "在访达中显示此应用",
                                "Show this app in Finder"
                            ))
                            .clicked()
                        {
                            if let Err(error) = platform::reveal(&app.path) {
                                self.notice = error;
                            }
                        }
                    });
                    if app.running {
                        ui.label(tx!(self, "请先退出应用。", "Quit the app first."));
                    }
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
                ui.heading(tx!(self, "确认移除应用", "Review app removal"));
                ui.label(tx!(
                    self,
                    "只将以下应用移至废纸篓。若厂商提供专用卸载器，请优先使用。",
                    "Only these apps will move to Trash. Use the vendor’s uninstaller if available."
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
                    if action_button(ui, tx!(self, "取消", "Cancel"), true, false).clicked() {
                        action = 1;
                    }
                    if action_button(ui, tx!(self, "移至废纸篓", "Move to Trash"), true, true)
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
                    if action_button(ui, tx!(self, "保留残留并关闭", "Keep leftovers and close"), true, false).clicked() { action = 1; }
                    if action_button(ui, tx!(self, "移走选中的残留", "Trash selected leftovers"), !self.residual_selected.is_empty(), true).clicked() { action = 2; }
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
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        Color32::from_rgb(241, 246, 253).to_normalized_gamma_f32()
    }

    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh(ctx);
        }
        let canvas = Color32::from_rgb(241, 246, 253);
        let accent = Color32::from_rgb(32, 87, 173);
        let ink = Color32::from_rgb(27, 51, 85);
        egui::SidePanel::left("navigation")
            .exact_width(177.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(18, 65, 128))
                    .inner_margin(egui::Margin::same(12)),
            )
            .show(ctx, |ui| {
                let area = ui.max_rect().expand(12.0);
                let mut gradient = egui::Mesh::default();
                gradient.colored_vertex(area.left_top(), Color32::from_rgb(14, 52, 106));
                gradient.colored_vertex(area.right_top(), Color32::from_rgb(22, 79, 145));
                gradient.colored_vertex(area.right_bottom(), Color32::from_rgb(28, 110, 193));
                gradient.colored_vertex(area.left_bottom(), Color32::from_rgb(18, 72, 139));
                gradient.add_triangle(0, 1, 2);
                gradient.add_triangle(0, 2, 3);
                ui.painter().add(egui::Shape::mesh(gradient));
                let drag_area = egui::Rect::from_min_max(
                    egui::pos2(area.left() + 91.0, area.top()),
                    egui::pos2(area.right(), area.top() + 35.0),
                );
                if ui
                    .interact(
                        drag_area,
                        egui::Id::new("sidebar_window_drag"),
                        Sense::click_and_drag(),
                    )
                    .drag_started()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                ui.add_space(24.0);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    if let Some(icon) = &self.brand {
                        ui.image((icon.id(), egui::vec2(28.0, 28.0)));
                    }
                    ui.label(
                        RichText::new("LastTrace")
                            .strong()
                            .size(18.0)
                            .color(Color32::WHITE),
                    );
                });
                ui.add_space(24.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(44, 107, 185))
                    .corner_radius(8)
                    .inner_margin(9)
                    .show(ui, |ui| {
                        ui.set_min_width((ui.available_width() - 2.0).max(0.0));
                        ui.label(
                            RichText::new(tx!(self, "应用卸载", "Uninstall apps"))
                                .strong()
                                .color(Color32::from_rgb(242, 248, 255)),
                        );
                    });
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.add_space(16.);
                    egui::Frame::new()
                        .fill(Color32::from_white_alpha(21))
                        .stroke(egui::Stroke::new(1.0, Color32::from_white_alpha(46)))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (icon, _) =
                                    ui.allocate_exact_size(egui::Vec2::splat(22.), Sense::hover());
                                let screen = egui::Rect::from_center_size(
                                    icon.center() - egui::vec2(0., 1.),
                                    egui::vec2(16., 11.),
                                );
                                let stroke =
                                    egui::Stroke::new(1.3, Color32::from_rgb(228, 241, 255));
                                ui.painter().rect_stroke(
                                    screen,
                                    2,
                                    stroke,
                                    egui::StrokeKind::Inside,
                                );
                                ui.painter().line_segment(
                                    [
                                        screen.center_bottom(),
                                        screen.center_bottom() + egui::vec2(0., 3.),
                                    ],
                                    stroke,
                                );
                                ui.painter().hline(
                                    (screen.center().x - 4.)..=(screen.center().x + 4.),
                                    screen.bottom() + 3.,
                                    stroke,
                                );
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&self.hostname)
                                                .strong()
                                                .size(13.)
                                                .color(Color32::WHITE),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&self.hostname);
                                    ui.label(
                                        RichText::new(tx!(self, "本机", "Local Mac"))
                                            .small()
                                            .color(Color32::from_rgb(193, 217, 246)),
                                    );
                                });
                            });
                        });
                    ui.add_sized(
                        [ui.available_width(), 20.],
                        egui::Label::new(
                            RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                .size(14.)
                                .color(Color32::from_rgb(193, 217, 246)),
                        )
                        .halign(egui::Align::Center),
                    );
                });
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(canvas)
                    .inner_margin(egui::Margin::symmetric(15, 7)),
            )
            .show(ctx, |ui| {
                ui.add_space(9.0);
                ui.horizontal(|ui| {
                    ui.heading(
                        RichText::new(tx!(self, "应用卸载", "Uninstall apps"))
                            .size(23.0)
                            .strong()
                            .color(ink),
                    );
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
                        if button_light::button(
                            ui,
                            !self.scanning && !self.working,
                            egui::Button::new("↻"),
                        )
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
                        (Filter::Removable, tx!(self, "可移除", "Removable")),
                        (Filter::Protected, tx!(self, "不可移除", "Unavailable")),
                    ] {
                        let current = self.filter == filter;
                        let button = egui::Button::new(
                            RichText::new(label)
                                .color(if current { accent } else { ink })
                                .size(12.5),
                        )
                        .fill(if current {
                            Color32::from_rgb(213, 230, 253)
                        } else {
                            canvas
                        })
                        .stroke(egui::Stroke::new(
                            1.0,
                            if current {
                                Color32::from_rgb(167, 200, 246)
                            } else {
                                Color32::from_rgb(220, 230, 242)
                            },
                        ))
                        .corner_radius(7)
                        .min_size(egui::vec2(66.0, 26.0));
                        if button_light::button(ui, true, button).clicked() {
                            if self.filter != filter {
                                self.filter = filter;
                                self.expanded = None;
                            }
                        }
                    }
                    if self.scanning || self.size_scan {
                        ui.spinner();
                    }
                });
                let apps = self.matching();
                let width = (ui.available_width() - table::RIGHT_INSET).max(0.0);
                let columns = Columns::new(ui.next_widget_position().x, width);
                self.table_header(ui, columns, &apps);
                if !self.notice.is_empty() {
                    ui.label(&self.notice);
                }
                let table_height = (ui.available_height() - 54.0).max(72.0);
                egui::ScrollArea::vertical()
                    .max_height(table_height)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (index, app) in apps.iter().enumerate() {
                            ui.push_id(&app.path, |ui| self.draw_app(ui, app, columns, ctx, index));
                        }
                        if apps.is_empty() && !self.scanning {
                            ui.label(tx!(self, "未找到匹配的应用。", "No matching apps."));
                        }
                    });
                ui.separator();
                ui.horizontal(|ui| {
                    let hidden = self.selected.len().saturating_sub(
                        apps.iter()
                            .filter(|app| self.selected.contains(&app.path))
                            .count(),
                    );
                    ui.label(format!(
                        "{} {}",
                        tx!(self, "已选择", "Selected:"),
                        self.selected.len()
                    ));
                    if hidden != 0 {
                        ui.label(format!(
                            "{} {}",
                            tx!(self, "其中不在当前列表：", "Outside this view:"),
                            hidden
                        ));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.working {
                            if action_button(
                                ui,
                                tx!(self, "停止后续卸载", "Stop remaining uninstalls"),
                                true,
                                false,
                            )
                            .clicked()
                            {
                                self.cancel.store(true, AtomicOrdering::Relaxed);
                            }
                            ui.spinner();
                        } else if action_button(
                            ui,
                            tx!(self, "卸载所选应用", "Uninstall selected"),
                            !self.selected.is_empty() && !self.scanning,
                            true,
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

#[cfg(test)]
mod ui_tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect, Vec2};

    fn pointer(at: Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(at),
            Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn registered_row_checkbox_and_vector_disclosure_are_independent() {
        let context = egui::Context::default();
        let mut app = LastTrace::new_with_scan(&context, false);
        let item = App {
            path: PathBuf::from("/Applications/LastTrace Safe UI Fixture.app"),
            bundle_id: "org.example.lasttrace-ui-fixture".into(),
            name: "An unusually long fixture name that must not shift the next column".into(),
            version: "1.0.0".into(),
            kind: Kind::Desktop,
            running: false,
            size: Some(1024),
            created: None,
            icon: None,
        };
        app.icons.insert(item.path.clone(), None);
        let step = |app: &mut LastTrace, events: Vec<Event>| {
            let mut targets = (Pos2::ZERO, Pos2::ZERO);
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(970.0, 650.0))),
                events,
                ..Default::default()
            };
            let _ = context.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let cols = Columns::new(ui.next_widget_position().x, 755.0);
                    app.table_header(ui, cols, std::slice::from_ref(&item));
                    let row = Rect::from_min_size(
                        ui.next_widget_position(),
                        Vec2::new(cols.width(), table::ROW_HEIGHT),
                    );
                    targets = (
                        cols.cell(row, Cell::Check).center(),
                        cols.cell(row, Cell::More).center(),
                    );
                    ui.push_id(&item.path, |ui| app.draw_app(ui, &item, cols, ctx, 0));
                });
            });
            targets
        };
        let (check, more) = step(&mut app, vec![]);
        step(&mut app, vec![Event::PointerMoved(check)]);
        step(&mut app, pointer(check, true));
        step(&mut app, pointer(check, false));
        assert!(app.selected.contains(&item.path));
        assert!(app.expanded.is_none());
        step(&mut app, vec![Event::PointerMoved(more)]);
        step(&mut app, pointer(more, true));
        step(&mut app, pointer(more, false));
        assert_eq!(app.expanded.as_ref(), Some(&item.path));
        assert!(app.selected.contains(&item.path));
        assert!(app.confirmation.is_none());
        assert!(!app.working);
    }
}
