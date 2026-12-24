#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

#[cfg(windows)]
mod app_icon;
#[cfg(any(windows, test))]
mod app_size;
#[cfg(windows)]
mod app_usage;
#[cfg(any(windows, test))]
mod hoyo_size;
#[macro_use]
mod i18n;
mod batch;
mod button_light;
mod cleanup;
mod core;
#[cfg(windows)]
mod force_removal;
mod window_chrome;
#[cfg(any(windows, test))]
mod window_shape;
#[cfg(windows)]
mod windows;

use crate::core::{AppEntry, AppKind};
use eframe::egui::{
    self, Align, Color32, FontId, Frame, Layout, Margin, RichText, Sense, Stroke, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

const INK: Color32 = Color32::from_rgb(25, 40, 64);
const MUTED: Color32 = Color32::from_rgb(74, 92, 119);
const BG: Color32 = Color32::from_rgb(240, 247, 255);
const LINE: Color32 = Color32::from_rgb(214, 227, 245);
const BLUE: Color32 = Color32::from_rgb(23, 83, 173);
const BLUE_BG: Color32 = Color32::from_rgb(226, 240, 255);
const RED: Color32 = Color32::from_rgb(168, 42, 57);
const WHITE: Color32 = Color32::WHITE;
const PANEL: Color32 = Color32::from_rgb(15, 35, 72);
const TABLE_HEAD: Color32 = Color32::from_rgb(235, 243, 254);

const NAV_TEXT: Color32 = Color32::from_rgb(228, 241, 255);
const NAV_MUTED: Color32 = Color32::from_rgb(193, 217, 246);
const CANVAS_LOW: Color32 = Color32::from_rgb(221, 237, 254);
const RAIL_END: Color32 = Color32::from_rgb(31, 94, 167);
const ACTION_LOW: Color32 = Color32::from_rgb(32, 103, 203);
const ACTION_HIGH: Color32 = Color32::from_rgb(23, 75, 163);

fn main() -> eframe::Result<()> {
    let brand = image::load_from_memory_with_format(
        include_bytes!("../assets/lasttrace.png"),
        image::ImageFormat::Png,
    )
    .expect("valid bundled icon")
    .into_rgba8();
    let (width, height) = brand.dimensions();
    let options = eframe::NativeOptions {
        centered: true,
        viewport: egui::ViewportBuilder::default()
            .with_icon(egui::IconData {
                rgba: brand.into_raw(),
                width,
                height,
            })
            .with_decorations(false)
            .with_resizable(true)
            .with_inner_size([1450.0, 850.0])
            .with_min_inner_size([1060.0, 590.0]),
        ..Default::default()
    };
    eframe::run_native(
        "LastTrace",
        options,
        Box::new(|cc| {
            apply_style(&cc.egui_ctx);
            Ok(Box::new(LastTrace::new(&cc.egui_ctx)))
        }),
    )
}

fn apply_style(ctx: &egui::Context) {
    let mut style = egui::Style {
        visuals: egui::Visuals::light(),
        ..Default::default()
    };
    style.spacing.item_spacing = egui::vec2(8.0, 9.0);
    style.visuals.override_text_color = Some(INK);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1_f32, LINE);
    style.visuals.selection.bg_fill = BLUE_BG;
    style.visuals.selection.stroke = Stroke::new(1.5_f32, BLUE);
    style.spacing.button_padding = egui::vec2(10., 5.);
    style.visuals.extreme_bg_color = WHITE;
    style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(4);
    style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(4);
    style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(4);
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1_f32, LINE);
    style.visuals.widgets.inactive.bg_fill = BG;
    style.visuals.widgets.inactive.weak_bg_fill = BG;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BLUE);
    style.visuals.widgets.hovered.bg_fill = BLUE_BG;
    style.visuals.widgets.hovered.weak_bg_fill = BLUE_BG;
    style.visuals.widgets.active.bg_fill = BLUE_BG;
    style.visuals.widgets.active.weak_bg_fill = BLUE_BG;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.5_f32, BLUE);
    style.visuals.widgets.inactive.fg_stroke.color = INK;
    style.visuals.widgets.hovered.fg_stroke.color = BLUE;
    style.visuals.widgets.active.fg_stroke.color = BLUE;
    for (text_style, size) in [
        (egui::TextStyle::Body, 14.),
        (egui::TextStyle::Button, 14.),
        (egui::TextStyle::Small, 12.),
        (egui::TextStyle::Heading, 23.),
    ] {
        style
            .text_styles
            .insert(text_style, FontId::proportional(size));
    }
    ctx.set_style(style);
    let paths = [
        ("C:/Windows/Fonts/msyh.ttc", 0),
        ("C:/Windows/Fonts/simsun.ttc", 0),
        ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
    ];
    let mut fonts = egui::FontDefinitions::default();
    if let Ok(bytes) = std::fs::read("C:/Windows/Fonts/segoeui.ttf") {
        fonts.font_data.insert(
            "system-ui".into(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "system-ui".into());
    }
    if let Some((bytes, index)) = paths
        .iter()
        .find_map(|(p, i)| std::fs::read(p).ok().map(|b| (b, *i)))
    {
        let mut cjk = egui::FontData::from_owned(bytes);
        cjk.index = index;
        fonts.font_data.insert("system-cjk".into(), Arc::new(cjk));
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .push("system-cjk".into());
        }
    }
    ctx.set_fonts(fonts);
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Direct,
    Admin,
    Running,
    Blocked,
}
const FILTERS: [Filter; 3] = [Filter::All, Filter::Direct, Filter::Blocked];
impl Filter {
    fn label(self) -> &'static str {
        match self {
            Self::All => tr!("全部", "All"),
            Self::Direct => tr!("可直接卸载", "Ready"),
            Self::Admin => tr!("需管理员权限", "Admin required"),
            Self::Running => tr!("正在运行", "Running"),
            Self::Blocked => tr!("不可卸载", "Unavailable"),
        }
    }
    fn matches(self, app: &AppEntry, meta: Option<&AppMeta>) -> bool {
        self == Self::All || self == status(app, meta)
    }
}

#[derive(Default)]
struct AppMeta {
    system: bool,
    admin: bool,
    running: bool,
    last_used: Option<String>,
    source: Option<&'static str>,
}

struct Inventory {
    apps: Vec<AppEntry>,
    warnings: Vec<String>,
    meta: HashMap<String, AppMeta>,
    icons: HashMap<String, Vec<u8>>,
}
fn status(app: &AppEntry, meta: Option<&AppMeta>) -> Filter {
    if meta.is_some_and(|m| m.running) {
        Filter::Running
    } else if app.uninstall.is_none() {
        Filter::Blocked
    } else if meta.is_some_and(|m| m.admin) {
        Filter::Admin
    } else {
        Filter::Direct
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Name,
    Size,
    SizeAscending,
    Date,
}

impl Sort {
    fn column(self) -> Self {
        match self {
            Self::SizeAscending => Self::Size,
            other => other,
        }
    }

    fn after_click(self, column: Self) -> Self {
        match (self, column) {
            (Self::Size, Self::Size) => Self::SizeAscending,
            (_, column) => column,
        }
    }

    fn ascending(self) -> bool {
        matches!(self, Self::Name | Self::SizeAscending)
    }
}

fn compare_sizes(a: Option<u64>, b: Option<u64>, ascending: bool) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (Some(a), Some(b)) if ascending => a.cmp(&b),
        (Some(a), Some(b)) => b.cmp(&a),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}
#[derive(Clone)]
enum Confirm {
    Uninstall(AppEntry),
    Batch {
        queue: Vec<AppEntry>,
        excluded: Vec<(String, String)>,
    },
}
enum ResultEvent {
    Inventory(Result<Inventory, String>),
    Uninstall(AppEntry, Result<(), String>),
    Scanned(cleanup::Review),
    CleanupFinished(Vec<cleanup::Outcome>),
    #[cfg(windows)]
    ForcePreview(Result<force_removal::Plan, String>),
    #[cfg(windows)]
    ForceFinished(Result<force_removal::Outcome, String>),
    Batch(batch::BatchResult),
    #[cfg(windows)]
    MeasuredSize(String, Result<Option<u64>, String>),
}

#[cfg(windows)]
struct SizeRun {
    rx: Receiver<(String, u64, app_size::Attribution)>,
    cancel: Arc<AtomicBool>,
}
#[cfg(windows)]
impl Drop for SizeRun {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

struct QueueRun {
    cancel: Arc<AtomicBool>,
    progress: Arc<Mutex<(usize, String)>>,
    total: usize,
}

fn batch_eligible(app: &AppEntry, meta: Option<&AppMeta>) -> bool {
    app.uninstall.is_some() && !meta.is_some_and(|m| m.running)
}

struct LastTrace {
    #[cfg(windows)]
    window_shape: window_shape::WindowShape,
    computer_name: String,
    #[cfg(windows)]
    force_plan: Option<force_removal::Plan>,
    #[cfg(windows)]
    force_recovery: Option<PathBuf>,
    apps: Vec<AppEntry>,
    folder_sizes: HashSet<String>,
    shared_sizes: HashMap<String, u64>,
    #[cfg(windows)]
    size_run: Option<SizeRun>,
    meta: HashMap<String, AppMeta>,
    icons: HashMap<String, egui::TextureHandle>,
    checked: HashSet<String>,
    query: String,
    filter: Filter,
    sort: Sort,
    selected: Option<String>,
    rx: Option<Receiver<ResultEvent>>,
    activity: String,
    problem: bool,
    confirm: Option<Confirm>,
    scan: Option<cleanup::Review>,
    cleanup_outcome: Option<Vec<cleanup::Outcome>>,
    busy_text: &'static str,
    focus_search: bool,
    queue_run: Option<QueueRun>,
    batch_report: Option<(String, batch::BatchResult)>,
    batch_report_open: bool,
    brand: Option<egui::TextureHandle>,
}

impl LastTrace {
    fn new(ctx: &egui::Context) -> Self {
        let mut state = Self {
            #[cfg(windows)]
            window_shape: window_shape::WindowShape::default(),
            #[cfg(windows)]
            force_plan: None,
            #[cfg(windows)]
            force_recovery: None,
            computer_name: std::env::var("COMPUTERNAME")
                .ok()
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| tr!("本机", "This PC").into()),
            apps: Vec::new(),
            folder_sizes: HashSet::new(),
            shared_sizes: HashMap::new(),
            #[cfg(windows)]
            size_run: None,
            meta: HashMap::new(),
            icons: HashMap::new(),
            checked: HashSet::new(),
            query: String::new(),
            filter: Filter::All,
            sort: Sort::Name,
            selected: None,
            rx: None,
            activity: String::new(),
            problem: false,
            confirm: None,
            scan: None,
            cleanup_outcome: None,
            busy_text: "",
            focus_search: false,
            queue_run: None,
            batch_report: None,
            batch_report_open: false,
            brand: image::load_from_memory_with_format(
                include_bytes!("../assets/lasttrace.png"),
                image::ImageFormat::Png,
            )
            .ok()
            .map(|b| {
                let img = b.into_rgba8();
                ctx.load_texture(
                    "lasttrace-brand",
                    egui::ColorImage::from_rgba_unmultiplied(
                        [img.width() as usize, img.height() as usize],
                        img.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                )
            }),
        };
        state.refresh(ctx);
        state
    }
    fn start(
        &mut self,
        ctx: &egui::Context,
        description: &'static str,
        job: impl FnOnce() -> ResultEvent + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        self.rx = Some(rx);
        self.busy_text = description;
        self.problem = false;
        std::thread::spawn(move || {
            let _ = tx.send(job());
            ctx.request_repaint();
        });
    }
    fn refresh(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        {
            self.size_run = None;
        }
        self.start(
            ctx,
            tr!("正在读取应用列表…", "Reading installed apps…"),
            || ResultEvent::Inventory(detailed_inventory()),
        );
    }
    #[cfg(windows)]
    fn start_sizes(&mut self, ctx: &egui::Context) {
        if !self.apps.iter().any(|a| a.size_kib.is_none()) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let keep = cancel.clone();
        self.size_run = Some(SizeRun { rx, cancel });
        let apps = self.apps.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            app_size::estimate(
                &apps,
                || !keep.load(Ordering::Acquire),
                |id, kib, source| {
                    let _ = tx.send((id.to_owned(), kib, source));
                    ctx.request_repaint();
                },
            );
            drop(tx);
            ctx.request_repaint();
        });
    }

    #[cfg(windows)]
    fn poll_sizes(&mut self) {
        while let Some(run) = &self.size_run {
            match run.rx.try_recv() {
                Ok((id, kib, source)) => self.apply_folder_result(id, kib, source),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.size_run = None,
            }
        }
    }

    #[cfg(any(windows, test))]
    fn apply_folder_result(&mut self, id: String, kib: u64, source: app_size::Attribution) {
        use app_size::Attribution;
        if kib == 0 {
            return;
        }
        if matches!(
            source,
            Attribution::SharedCounted | Attribution::SharedReference
        ) {
            self.shared_sizes.insert(id.clone(), kib);
        }
        if !matches!(source, Attribution::SharedReference) {
            self.apply_size(id, kib);
        }
    }

    fn shown_size(&self, app: &AppEntry) -> Option<u64> {
        app.size_kib
            .or_else(|| self.shared_sizes.get(&app.id).copied())
    }

    #[cfg(any(windows, test))]
    fn apply_size(&mut self, id: String, kib: u64) {
        if kib != 0
            && let Some(app) = self.apps.iter_mut().find(|app| app.id == id)
            && app.size_kib.is_none()
        {
            app.size_kib = Some(kib);
            self.folder_sizes.insert(id);
        }
    }

    fn scanning_sizes(&self) -> bool {
        #[cfg(windows)]
        {
            self.size_run.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    fn scan_verified(&mut self, ctx: &egui::Context, apps: Vec<AppEntry>) {
        self.start(
            ctx,
            tr!(
                "正在检查卸载后的残留…",
                "Checking for leftovers after uninstall…"
            ),
            move || ResultEvent::Scanned(cleanup::scan(apps)),
        );
    }

    fn result(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.rx else {
            return;
        };
        let event = match rx.try_recv() {
            Ok(event) => event,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                self.queue_run = None;
                self.problem = true;
                self.activity = tr!(
                    "操作意外中止，请刷新后核对结果。",
                    "The operation stopped unexpectedly. Refresh to check the result."
                )
                .to_owned();
                return;
            }
        };
        self.rx = None;
        match event {
            ResultEvent::Inventory(Ok(report)) => {
                self.apps = report.apps;
                self.folder_sizes.clear();
                self.shared_sizes.clear();
                #[cfg(windows)]
                self.start_sizes(ctx);
                self.meta = report.meta;
                self.checked
                    .retain(|id| self.apps.iter().any(|a| a.id == *id));
                self.icons = report
                    .icons
                    .into_iter()
                    .filter(|(_, bytes)| bytes.len() == 32 * 32 * 4)
                    .map(|(id, bytes)| {
                        let image = egui::ColorImage::from_rgba_unmultiplied([32, 32], &bytes);
                        let texture =
                            ctx.load_texture("app-icon", image, egui::TextureOptions::LINEAR);
                        (id, texture)
                    })
                    .collect();
                let warnings = report.warnings;
                if self
                    .selected
                    .as_ref()
                    .is_none_or(|id| !self.apps.iter().any(|a| a.id == *id))
                {
                    self.selected = None;
                }
                self.activity = if warnings.is_empty() {
                    trf!(
                        "清单已更新 · {} 个应用",
                        "List refreshed · {} apps",
                        self.apps.len()
                    )
                } else {
                    self.problem = true;
                    trf!(
                        "找到 {} 个应用 · {}",
                        "Found {} apps · {}",
                        self.apps.len(),
                        warnings.join(" · ")
                    )
                };
            }
            ResultEvent::Inventory(Err(e)) | ResultEvent::Uninstall(_, Err(e)) => {
                self.problem = true;
                self.activity = e;
            }
            ResultEvent::Uninstall(app, Ok(())) => self.scan_verified(ctx, vec![app]),
            ResultEvent::Batch(report) => {
                self.queue_run = None;
                for app in &report.succeeded {
                    self.checked.remove(&app.id);
                }
                let mut summary = trf!(
                    "批量卸载 · 已确认移除 {} 项",
                    "Batch uninstall · {} removals verified",
                    report.succeeded.len()
                );
                if let Some((app, reason)) = report.failure.as_ref() {
                    summary += &trf!(
                        "；在「{}」处停止：{}",
                        "; stopped at {}: {}",
                        app.name,
                        reason
                    );
                } else if report.cancelled {
                    summary += tr!("；已停止队列", "; queue stopped");
                }
                if !report.remaining.is_empty() {
                    summary += &trf!("；{} 项未执行", "; {} skipped", report.remaining.len());
                }
                let verified = report.succeeded.clone();
                self.batch_report = Some((summary, report));
                if verified.is_empty() {
                    self.refresh(ctx);
                } else {
                    self.scan_verified(ctx, verified);
                }
            }
            #[cfg(windows)]
            ResultEvent::MeasuredSize(id, result) => match result {
                Ok(Some(kib)) => {
                    self.apply_size(id, kib);
                    self.activity = tr!("目录大小已更新", "Folder size updated").to_owned();
                }
                Ok(None) => {
                    self.activity = tr!("未选择目录", "No folder selected").to_owned();
                }
                Err(reason) => {
                    self.problem = true;
                    self.activity = reason;
                }
            },
            ResultEvent::Scanned(review) => {
                self.scan = Some(review);
                self.refresh(ctx);
            }
            #[cfg(windows)]
            ResultEvent::ForcePreview(Ok(plan)) => self.force_plan = Some(plan),
            #[cfg(windows)]
            ResultEvent::ForcePreview(Err(error)) | ResultEvent::ForceFinished(Err(error)) => {
                self.problem = true;
                self.activity = error;
            }
            #[cfg(windows)]
            ResultEvent::ForceFinished(Ok(outcome)) => {
                self.force_recovery = Some(outcome.recovery_dir);
                self.refresh(ctx);
            }
            ResultEvent::CleanupFinished(outcome) => {
                self.problem = outcome.iter().any(|item| item.result.is_err());
                self.activity = trf!(
                    "残留处理完成 · {} 项已移到隔离区",
                    "Leftover cleanup · {} moved to quarantine",
                    outcome.iter().filter(|item| item.result.is_ok()).count()
                );
                self.cleanup_outcome = Some(outcome);
            }
        }
    }
}

impl eframe::App for LastTrace {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        #[cfg(windows)]
        self.window_shape.sync(ctx, _frame);
        self.render(ctx);
    }
}

impl LastTrace {
    fn render_cleanup(&mut self, ctx: &egui::Context) {
        if let Some(review) = self.scan.as_mut() {
            let modal = review_modal("review_leftovers").show(ctx, |ui| {
                ui.set_width(550.);
                ui.heading(tr!("卸载后的残留", "Leftovers after uninstall"));
                ui.label(RichText::new(trf!("已检查 {} 个已卸载应用", "Checked {} removed apps", review.app_count)).color(MUTED));
                ui.add_space(6.);
                if review.candidates.is_empty() {
                    ui.label(tr!("在当前支持的范围内未找到残留文件夹。没有改动文件。", "No leftover folders found within the supported scope. No files changed."));
                } else {
                    ui.label(tr!("勾选要移除的文件夹。所选项会移到隔离区，可按原始路径恢复；可能包含设置或个人文件。", "Select folders to remove. They will be moved to recoverable quarantine and may contain settings or personal files."));
                    egui::ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                        for item in &mut review.candidates {
                            detail_card(ui, |ui| {
                                ui.checkbox(&mut item.selected, RichText::new(&item.app.name).strong());
                                ui.add(egui::Label::new(RichText::new(item.path.to_string_lossy()).small().color(MUTED)).wrap());
                            });
                        }
                    });
                }
                if let Some(note) = &review.note {
                    ui.label(RichText::new(note).small().color(MUTED));
                }
                ui.add_space(12.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let apply = if review.candidates.is_empty() {
                        false
                    } else {
                        let count = review.candidates.iter().filter(|item| item.selected).count();
                        action_button(ui, &trf!("移除所选（{}）", "Remove selected ({})", count), count > 0 && self.rx.is_none(), true).clicked()
                    };
                    let cancel = action_button(ui, if review.candidates.is_empty() { tr!("关闭", "Close") } else { tr!("取消", "Cancel") }, true, false).clicked();
                    (apply, cancel)
                }).inner
            });
            if modal.inner.0 {
                let selected = self.scan.take().expect("open review").into_selected();
                self.start(
                    ctx,
                    tr!("正在移动选中的文件夹…", "Moving selected folders…"),
                    move || ResultEvent::CleanupFinished(cleanup::apply(selected)),
                );
            } else if modal.inner.1 || modal.should_close() {
                self.scan = None;
            }
        }
        if let Some(outcome) = &self.cleanup_outcome {
            let modal = review_modal("cleanup_outcome").show(ctx, |ui| {
                ui.set_width(535.);
                ui.heading(tr!("残留处理结果", "Leftover cleanup results"));
                egui::ScrollArea::vertical()
                    .max_height(300.)
                    .show(ui, |ui| {
                        for item in outcome {
                            detail_card(ui, |ui| match &item.result {
                                Ok(destination) => {
                                    ui.label(
                                        RichText::new(trf!(
                                            "已移到隔离区 · {}",
                                            "Quarantined · {}",
                                            item.app_name
                                        ))
                                        .strong(),
                                    );
                                    ui.add(egui::Label::new(destination.to_string_lossy()).wrap());
                                }
                                Err(error) => {
                                    ui.label(
                                        RichText::new(trf!(
                                            "未移动 · {}",
                                            "Not moved · {}",
                                            item.app_name
                                        ))
                                        .color(RED)
                                        .strong(),
                                    );
                                    ui.add(egui::Label::new(item.path.to_string_lossy()).wrap());
                                    ui.label(error);
                                }
                            });
                        }
                    });
                ui.add_space(8.);
                action_button(ui, tr!("完成", "Done"), true, true).clicked()
            });
            if modal.inner || modal.should_close() {
                self.cleanup_outcome = None;
            }
        }
    }

    fn compare_apps(&self, a: &AppEntry, b: &AppEntry) -> std::cmp::Ordering {
        match self.sort {
            Sort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            Sort::Size | Sort::SizeAscending => compare_sizes(
                self.shown_size(a),
                self.shown_size(b),
                self.sort.ascending(),
            ),
            Sort::Date => b.install_date.cmp(&a.install_date),
        }
        .then_with(|| a.name.cmp(&b.name))
        .then_with(|| a.id.cmp(&b.id))
    }

    fn batch_selection(&self) -> (Vec<AppEntry>, Vec<(String, String)>) {
        let mut queue = Vec::new();
        let mut excluded = Vec::new();
        let mut checked: Vec<_> = self
            .apps
            .iter()
            .filter(|a| self.checked.contains(&a.id))
            .collect();
        checked.sort_by(|a, b| self.compare_apps(a, b));
        for app in checked {
            let meta = self.meta.get(&app.id);
            if batch_eligible(app, meta) {
                queue.push(app.clone());
            } else {
                excluded.push((app.name.clone(), status(app, meta).label().to_owned()));
            }
        }
        (queue, excluded)
    }

    #[cfg(windows)]
    fn render_force(&mut self, ctx: &egui::Context) {
        if let Some(plan) = &self.force_plan {
            let modal = review_modal("force_removal").show(ctx, |ui| {
                ui.set_width(535.);
                ui.heading(tr!("强制移除", "Force removal"));
                ui.label(tr!("仅用于卸载程序损坏的情况。不运行原卸载程序。先备份注册项，文件移到隔离区，不永久删除。", "For a broken uninstaller only. Its command will not run. The entry is backed up and files go to recoverable quarantine."));
                detail_card(ui, |ui| {
                    ui.label(RichText::new(tr!("应用安装目录", "App installation folder")).strong());
                    ui.add(egui::Label::new(plan.folder.to_string_lossy()).wrap());
                    ui.label(RichText::new(tr!("将备份并移除的卸载注册项", "Uninstall entry to back up and remove")).strong());
                    ui.add(egui::Label::new(&plan.registration).wrap());
                });
                ui.add_space(8.);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let apply = action_button(ui, tr!("备份并强制移除", "Back up and remove"), self.rx.is_none(), true).clicked();
                    let cancel = action_button(ui, tr!("取消", "Cancel"), true, false).clicked();
                    (apply, cancel)
                }).inner
            });
            if modal.inner.0 {
                let plan = self.force_plan.take().expect("open force plan");
                self.start(
                    ctx,
                    tr!("正在备份并强制移除…", "Backing up and removing…"),
                    move || ResultEvent::ForceFinished(force_removal::execute(plan)),
                );
            } else if modal.inner.1 || modal.should_close() {
                self.force_plan = None;
            }
        } else if let Some(location) = &self.force_recovery {
            let modal = review_modal("force_recovery").show(ctx, |ui| {
                ui.set_width(466.);
                ui.heading(tr!("已移除，可恢复", "Removed and recoverable"));
                ui.label(tr!(
                    "备份中包含卸载注册项、隔离目录位置和恢复说明。",
                    "The recovery folder contains the backed-up uninstall entry and instructions."
                ));
                ui.add(egui::Label::new(location.to_string_lossy()).wrap());
                ui.horizontal(|ui| {
                    if action_button(ui, tr!("复制路径", "Copy path"), true, false).clicked() {
                        ctx.copy_text(location.to_string_lossy().into_owned());
                    }
                    action_button(ui, tr!("完成", "Done"), true, true).clicked()
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                self.force_recovery = None;
            }
        }
    }

    fn render_uninstaller(&mut self, ctx: &egui::Context, window_input: bool) {
        let selected_count = self.checked.len();
        let eligible = self
            .apps
            .iter()
            .filter(|app| {
                self.checked.contains(&app.id) && batch_eligible(app, self.meta.get(&app.id))
            })
            .count();
        let hidden_count = self
            .apps
            .iter()
            .filter(|app| {
                self.checked.contains(&app.id)
                    && (!self.filter.matches(app, self.meta.get(&app.id))
                        || !matches_search(app, &self.query))
            })
            .count();
        let mut request_batch = false;
        egui::TopBottomPanel::bottom("selection")
            .frame(
                Frame::new()
                    .fill(WHITE)
                    .stroke(Stroke::new(1_f32, LINE))
                    .inner_margin(Margin::symmetric(18, 10)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(if selected_count == 0 {
                            tr!("未选择应用", "No apps selected").to_owned()
                        } else {
                            trf!("已选 {} 项", "{} selected", selected_count)
                        })
                        .strong(),
                    );
                    if selected_count > 0
                        && self.rx.is_none()
                        && compact_action(ui, tr!("清除", "Clear"), true).clicked()
                    {
                        self.checked.clear();
                    }
                    if hidden_count > 0 {
                        ui.label(
                            RichText::new(trf!(
                                "{} 项不在当前筛选中",
                                "{} outside filter",
                                hidden_count
                            ))
                            .size(12.)
                            .color(MUTED),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if self.rx.is_some() {
                            if let Some(run) = &self.queue_run {
                                if compact_action(
                                    ui,
                                    tr!("停止后续", "Stop after this"),
                                    !run.cancel.load(Ordering::Acquire),
                                )
                                    .clicked()
                                {
                                    run.cancel.store(true, Ordering::Release);
                                }
                                if let Ok(progress) = run.progress.lock() {
                                    ui.label(trf!(
                                        "{} / {} · {}",
                                        "{} / {} · {}",
                                        progress.0,
                                        run.total,
                                        progress.1
                                    ));
                                }
                            } else {
                                ui.label(RichText::new(self.busy_text).color(MUTED));
                            }
                            ui.spinner();
                        } else {
                            request_batch = action_button(
                                ui,
                                tr!("卸载所选应用", "Uninstall selected"),
                                cfg!(windows) && eligible > 0,
                                true,
                            )
                            .on_disabled_hover_text(tr!(
                                "勾选未运行且支持卸载的应用",
                                "Check a supported app that is not running"
                            ))
                            .clicked();
                        }
                    });
                });
            });
        if request_batch {
            let (queue, excluded) = self.batch_selection();
            self.confirm = Some(Confirm::Batch { queue, excluded });
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::same(10)))
            .show(ctx, |ui| {
                workspace_gradient(ui);
                Frame::new()
                    .fill(WHITE)
                    .stroke(Stroke::new(1_f32, LINE))
                    .corner_radius(15)
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        let mut reload = false;
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(tr!("应用卸载", "App uninstaller"))
                                    .size(23.)
                                    .strong(),
                            );
                            ui.separator();
                            ui.label(
                                RichText::new(trf!("{} 个应用", "{} apps", self.apps.len()))
                                    .color(MUTED),
                            );
                            let (size, known) = self
                                .apps
                                .iter()
                                .filter_map(|a| a.size_kib)
                                .fold((0u64, 0usize), |(sum, n), x| (sum.saturating_add(x), n + 1));
                            if known > 0 {
                                ui.label(
                                    RichText::new(trf!(
                                        "约 {}",
                                        "Est. {}",
                                        format_size(Some(size))
                                    ))
                                    .strong()
                                    .color(BLUE),
                                )
                                .on_hover_text(trf!(
                                    "已知大小：{} / {} 个应用，含登记值和目录估算。不是可释放空间。",
                                    "Known sizes: {} / {} apps, from installers and folder estimates. Not reclaimable space.",
                                    known,
                                    self.apps.len()
                                ));
                            }
                            if self.scanning_sizes() {
                                ui.label(RichText::new(tr!("正在估算大小…", "Estimating sizes…")).small().color(MUTED));
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if window_chrome::controls(ui, window_input) {
                                    if let Some(run) = &self.queue_run {
                                        run.cancel.store(true, Ordering::Release);
                                    } else {
                                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                    }
                                }
                                ui.add_space(3.);
                                reload =
                                    window_chrome::refresh(ui, window_input && self.rx.is_none());
                                window_chrome::toolbar_drag_area(ui, window_input);
                            });
                        });
                        if reload {
                            self.refresh(ctx);
                        }
                        ui.add_space(7.);
                        ui.horizontal(|ui| {
                            let search_width = if ui.available_width() < 850. {
                                132.
                            } else {
                                177.
                            };
                            ui.allocate_ui_with_layout(
                                Vec2::new((ui.available_width() - search_width - 8.).max(64.), 35.),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.;
                                    ui.spacing_mut().button_padding = Vec2::new(10., 4.);
                                    for f in FILTERS {
                                        let count = self
                                            .apps
                                            .iter()
                                            .filter(|a| f.matches(a, self.meta.get(&a.id)))
                                            .count();
                                        let label = f.label();
                                        let active = self.filter == f;
                                        let tab = styled_button(
                                            ui, &format!("{label} {count}"), true,
                                            ButtonRole::Filter { selected: active },
                                        );
                                        if tab.clicked() {
                                            self.filter = f;
                                        }
                                    }
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let search = panel_search(
                                    ui,
                                    &mut self.query,
                                    tr!("搜索应用", "Search apps"),
                                    search_width,
                                );
                                if self.focus_search {
                                    search.request_focus();
                                    self.focus_search = false;
                                }
                            });
                        });
                        ui.add_space(7.);
                        let mut dismiss = false;
                        if let Some((message, report)) = self.batch_report.as_ref() {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(message)
                                        .size(12.)
                                        .color(if report.failure.is_some() { RED } else { BLUE }),
                                );
                                if compact_action(ui, tr!("逐项结果", "View results"), true).clicked() {
                                    self.batch_report_open = true;
                                }
                                dismiss = compact_action(ui, tr!("关闭", "Close"), true).clicked();
                            });
                        }
                        if dismiss {
                            self.batch_report = None;
                            self.batch_report_open = false;
                        }
                        if self.problem && !self.activity.is_empty() {
                            ui.label(RichText::new(&self.activity).size(12.).color(RED));
                        }
                        #[cfg(windows)]
                        let can_measure_folder = self.rx.is_none() && !self.scanning_sizes();
                        let mut shown: Vec<_> = self
                            .apps
                            .iter()
                            .filter(|a| {
                                self.filter.matches(a, self.meta.get(&a.id))
                                    && matches_search(a, &self.query)
                            })
                            .collect();
                        shown.sort_by(|a, b| self.compare_apps(a, b));
                        let cols = table_columns(ui.available_width() - 20.);
                        table_header(ui, &cols, &mut self.sort, &shown, &mut self.checked);
                        if shown.is_empty() {
                            ui.add_space(18.);
                            ui.label(if self.rx.is_some() {
                                tr!("正在读取应用列表…", "Reading installed apps…")
                            } else {
                                tr!("没有符合条件的应用。", "No matching apps.")
                            });
                            return;
                        }
                        let mut row_action = None;
                        #[cfg(windows)]
                        let mut measure_candidate: Option<AppEntry> = None;
                        #[cfg(windows)]
                        let mut force_candidate: Option<AppEntry> = None;
                        let mut opened_result = None;
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show_viewport(ui, |ui, viewport| {
                                // Keep the table responsive for long app lists. Materialize only the
                                // visible rows plus a small overscan; expanded details use one slot.
                                ui.spacing_mut().item_spacing.y = 0.;
                                let expanded = shown
                                    .iter()
                                    .position(|a| self.selected.as_deref() == Some(&a.id));
                                let mut skipped = 0.;
                                let mut y = 0.;
                                for (index, app) in shown.iter().enumerate() {
                                    let active = expanded == Some(index);
                                    let row = APP_ROW_HEIGHT;
                                    let extra = if active { APP_DETAIL_HEIGHT } else { 0. };
                                    let end = y + row + extra;
                                    if end < viewport.min.y - 100. || y > viewport.max.y + 100. {
                                        skipped += row + extra;
                                    } else {
                                        if skipped > 0. {
                                            ui.add_space(skipped);
                                            skipped = 0.;
                                        }
                                        ui.push_id(&app.id, |ui| {
                                            let top = ui.cursor().top();
                                            let (clicked, toggled) = app_row(
                                                ui,
                                                &cols,
                                                app,
                                                self.meta.get(&app.id),
                                                self.icons.get(&app.id),
                                                active,
                                                self.checked.contains(&app.id),
                                                self.folder_sizes.contains(&app.id),
                                                self.shared_sizes.get(&app.id).copied(),
                                            );
                                            let arrow = egui::Rect::from_min_size(
                                                egui::pos2(
                                                    ui.min_rect().left() + cols.iter().sum::<f32>(),
                                                    top,
                                                ),
                                                Vec2::new(20., APP_ROW_HEIGHT),
                                            );
                                            let toggle = ui.interact(
                                                arrow,
                                                ui.id().with("expand"),
                                                Sense::click(),
                                            );
                                            toggle.widget_info(|| {
                                                egui::WidgetInfo::labeled(
                                                    egui::WidgetType::Button,
                                                    true,
                                                    if active {
                                                        tr!("收起详情", "Collapse details")
                                                    } else {
                                                        tr!("展开详情", "Expand details")
                                                    },
                                                )
                                            });
                                            paint_chevron(
                                                ui.painter(),
                                                arrow.center(),
                                                active,
                                                MUTED,
                                            );
                                            if clicked || toggle.clicked() {
                                                self.selected = if active {
                                                    None
                                                } else {
                                                    Some(app.id.clone())
                                                };
                                            }
                                            if toggled && !self.checked.remove(&app.id) {
                                                self.checked.insert(app.id.clone());
                                            }
                                            if active {
                                                let start = ui.cursor().top();
                                                ui.add_space(APP_DETAIL_GAP);
                                                Frame::new()
                                                    .fill(BG)
                                                    .corner_radius(10)
                                                    .inner_margin(Margin::symmetric(14, 8))
                                                    .show(ui, |ui| {
                                                        ui.spacing_mut().item_spacing.y = 5.;
                                                        ui.set_min_width(ui.available_width());
                                                        ui.horizontal_wrapped(|ui| {
                                                            ui.label(
                                                                RichText::new(trf!(
                                                                    "安装：{}",
                                                                    "Installed: {}",
                                                                    show_date(&app.install_date)
                                                                ))
                                                                .small()
                                                                .color(MUTED),
                                                            );
                                                            if let Some(meta) =
                                                                self.meta.get(&app.id)
                                                                && let Some(recent) =
                                                                    meta.last_used.as_deref()
                                                            {
                                                                ui.label(
                                                                    RichText::new(trf!(
                                                                        "最近活动：{}",
                                                                        "Last activity: {}",
                                                                        recent
                                                                    ))
                                                                    .small()
                                                                    .color(MUTED),
                                                                );
                                                                if let Some(source) = meta.source {
                                                                    ui.label(
                                                                        RichText::new(
                                                                            usage_source(source),
                                                                        )
                                                                        .size(11.)
                                                                        .color(MUTED),
                                                                    );
                                                                }
                                                            }
                                                        });
                                                        let path = app
                                                            .install_location
                                                            .as_ref()
                                                            .map_or_else(
                                                                || {
                                                                    tr!(
                                                                        "没有可用的安装路径",
                                                                        "Install path unavailable"
                                                                    )
                                                                    .into()
                                                                },
                                                                |p| p.to_string_lossy(),
                                                            );
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(path.as_ref())
                                                                    .small()
                                                                    .color(MUTED),
                                                            )
                                                            .truncate(),
                                                        )
                                                        .on_hover_text(path);
                                                        ui.add_space(8.);
                                                        ui.horizontal(|ui| {
                                                            if action_button(
                                                                ui,
                                                                tr!("卸载…", "Uninstall…"),
                                                                cfg!(windows)
                                                                    && self.rx.is_none()
                                                                    && batch_eligible(
                                                                        app,
                                                                        self.meta.get(&app.id),
                                                                    ),
                                                                true,
                                                            )
                                                            .clicked()
                                                            {
                                                                row_action =
                                                                    Some(Confirm::Uninstall(
                                                                        (*app).clone(),
                                                                    ));
                                                            }
                                                            #[cfg(windows)]
                                                            if self.rx.is_none()
                                                                && app.id.starts_with("HKCU:")
                                                                && app.kind == AppKind::Desktop
                                                                && app.install_location.is_some()
                                                                && !self
                                                                    .meta
                                                                    .get(&app.id)
                                                                    .is_some_and(|m| {
                                                                        m.system || m.running
                                                                    })
                                                            {
                                                                let more = action_button(
                                                                    ui, tr!("更多", "More"), true, false,
                                                                );
                                                                action_menu(&more, |ui| {
                                                                    if styled_button(
                                                                        ui,
                                                                        tr!("强制移除…", "Force removal…"),
                                                                        true, ButtonRole::DangerMenu,
                                                                    ).clicked() {
                                                                        force_candidate = Some((*app).clone());
                                                                        ui.close();
                                                                    }
                                                                });
                                                            }
                                                            #[cfg(windows)]
                                                            if can_measure_folder
                                                                && app_size::supports_folder_measure(app)
                                                                && action_button(
                                                                    ui,
                                                                    tr!("测量目录…", "Measure folder…"),
                                                                    true,
                                                                    false,
                                                                )
                                                                .clicked()
                                                            {
                                                                measure_candidate = Some((*app).clone());
                                                            }
                                                            if let Some(folder) =
                                                                &app.install_location
                                                            {
                                                                if action_button(
                                                                    ui,
                                                                    tr!("复制路径", "Copy path"),
                                                                    true,
                                                                    false,
                                                                )
                                                                .clicked()
                                                                {
                                                                    ctx.copy_text(
                                                                        folder
                                                                            .to_string_lossy()
                                                                            .into_owned(),
                                                                    );
                                                                }
                                                                if action_button(
                                                                    ui,
                                                                    tr!("打开目录", "Open folder"),
                                                                    cfg!(windows),
                                                                    false,
                                                                )
                                                                .clicked()
                                                                {
                                                                    opened_result =
                                                                        Some(open_folder(folder));
                                                                }
                                                            }
                                                        });
                                                    });
                                                let used = ui.cursor().top() - start;
                                                ui.add_space((extra - used).max(0.));
                                            }
                                        });
                                    }
                                    y = end;
                                }
                                if skipped > 0. {
                                    ui.add_space(skipped);
                                }
                            });
                        #[cfg(windows)]
                        if let Some(app) = measure_candidate {
                            let apps = self.apps.clone();
                            self.start(
                                ctx,
                                tr!("选择并测量应用目录…", "Selecting and measuring the application folder…"),
                                move || {
                                    let result = app_size::measure_chosen_folder(&app, &apps);
                                    ResultEvent::MeasuredSize(app.id, result)
                                },
                            );
                        }
                        if let Some(action) = row_action {
                            self.confirm = Some(action);
                        }
                        #[cfg(windows)]
                        if let Some(app) = force_candidate {
                            self.start(
                                ctx,
                                tr!(
                                    "正在核对强制移除范围…",
                                    "Checking eligibility for force removal…"
                                ),
                                move || ResultEvent::ForcePreview(force_removal::preview(&app)),
                            );
                        }
                        if let Some(Err(error)) = opened_result {
                            self.problem = true;
                            self.activity = error;
                        }
                    });
            });
    }

    fn render(&mut self, ctx: &egui::Context) {
        self.result(ctx);
        #[cfg(windows)]
        self.poll_sizes();
        if let Some(run) = &self.queue_run
            && ctx.input(|i| i.viewport().close_requested())
        {
            run.cancel.store(true, Ordering::Release);
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }

        let keyboard_ready =
            self.confirm.is_none() && self.scan.is_none() && self.cleanup_outcome.is_none();
        #[cfg(windows)]
        let keyboard_ready =
            keyboard_ready && self.force_plan.is_none() && self.force_recovery.is_none();
        if keyboard_ready && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            self.focus_search = true;
        }
        if keyboard_ready && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab))
        {
            let current = FILTERS.iter().position(|f| *f == self.filter).unwrap_or(0);
            self.filter = FILTERS[(current + 1) % FILTERS.len()];
        }
        if keyboard_ready && self.rx.is_none() && ctx.input(|i| i.key_pressed(egui::Key::F5)) {
            self.refresh(ctx);
        }
        egui::SidePanel::left("navigation")
            .exact_width(218.)
            .resizable(false)
            .frame(Frame::new().fill(PANEL).inner_margin(Margin::same(14)))
            .show(ctx, |ui| {
                let full = ui.max_rect().expand(14.);
                paint_gradient(
                    ui.painter(),
                    full,
                    0.,
                    PANEL,
                    RAIL_END,
                    Vec2::new(0.18, 0.82),
                );
                let brand = ui.horizontal(|ui| {
                    if let Some(tex) = &self.brand {
                        ui.image((tex.id(), Vec2::splat(34.)));
                    }
                    ui.label(RichText::new("LastTrace").size(21.).strong().color(WHITE));
                });
                let brand_rect = brand.response.rect.expand2(Vec2::new(3., 1.));
                window_chrome::drag_area(ui, "brand-drag", brand_rect, keyboard_ready);
                ui.add_space(24.);
                uninstall_sidebar_label(ui);
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(16.);
                    Frame::new()
                        .fill(Color32::from_white_alpha(21))
                        .stroke(Stroke::new(1_f32, Color32::from_white_alpha(46)))
                        .corner_radius(10)
                        .inner_margin(Margin::same(10))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let (icon, _) =
                                    ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
                                let p = ui.painter();
                                let screen = egui::Rect::from_center_size(
                                    icon.center() - Vec2::new(0., 1.),
                                    Vec2::new(16., 11.),
                                );
                                let stroke = Stroke::new(1.3_f32, NAV_TEXT);
                                p.rect_stroke(screen, 2, stroke, egui::StrokeKind::Inside);
                                p.line_segment(
                                    [
                                        screen.center_bottom(),
                                        screen.center_bottom() + Vec2::new(0., 3.),
                                    ],
                                    stroke,
                                );
                                p.hline(
                                    (screen.center().x - 4.)..=(screen.center().x + 4.),
                                    screen.bottom() + 3.,
                                    stroke,
                                );
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&self.computer_name)
                                                .strong()
                                                .size(13.)
                                                .color(WHITE),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&self.computer_name);
                                    ui.label(
                                        RichText::new(tr!("本机", "Local PC"))
                                            .small()
                                            .color(NAV_MUTED),
                                    );
                                });
                            });
                        });
                    let version = env!("CARGO_PKG_VERSION");
                    ui.add_sized(
                        [ui.available_width(), 20.0],
                        egui::Label::new(
                            RichText::new(format!("v{version}"))
                                .size(14.0)
                                .color(NAV_MUTED),
                        )
                        .halign(Align::Center),
                    );
                });
            });
        self.render_uninstaller(ctx, keyboard_ready);
        window_chrome::resize_edges(ctx, keyboard_ready);
        #[cfg(windows)]
        if self.force_plan.is_some() || self.force_recovery.is_some() {
            self.render_force(ctx);
            return;
        }
        if self.scan.is_some() || self.cleanup_outcome.is_some() {
            self.render_cleanup(ctx);
            return;
        }
        if self.batch_report_open
            && let Some((_, report)) = &self.batch_report
        {
            egui::Window::new(tr!("批量卸载结果", "Batch uninstall results"))
                .open(&mut self.batch_report_open)
                .collapsible(false)
                .default_width(500.)
                .show(ctx, |ui| show_batch_result(ui, report));
        }
        if let Some(action) = self.confirm.clone() {
            let modal = review_modal("confirm_change").show(ctx, |ui| {
                ui.set_max_width(430.);
                match &action {
                    Confirm::Uninstall(app) => {
                        ui.heading(trf!("卸载「{}」？", "Uninstall {}?", app.name));
                        ui.label(tr!("会打开已注册的卸载程序，或卸载当前用户的商店应用。Windows 可能要求确认管理员权限。卸载完成后会扫描，只有你确认才会清理。", "Windows may ask for admin confirmation. After verified removal, review the leftovers before anything is moved."));
                    }
                    Confirm::Batch { queue, excluded } => {
                        ui.heading(trf!("确认批量卸载 {} 个应用", "Uninstall {} apps?",queue.len()));
                        ui.label(tr!("按清单顺序逐个启动原卸载程序。遇到失败或无法核对结果时停止。只扫描已确认卸载的应用。", "Runs each uninstaller in order and stops on failure. Only verified removals are scanned for leftovers."));
                        egui::ScrollArea::vertical().max_height(235.).show(ui,|ui|{
                            for (index,app) in queue.iter().enumerate() {
                                ui.label(format!("{}. {}  ·  {}", index+1,app.name,status(app,self.meta.get(&app.id)).label()));
                            }
                            if !excluded.is_empty() {
                                ui.separator();
                                ui.label(tr!("以下已勾选应用不会卸载：", "These selected apps will be skipped:"));
                                for (name,reason) in excluded { ui.label(format!("{name} · {reason}")); }
                            }
                        });
                    }

                }
                ui.add_space(8.);
                let mut accepted = false;
                let mut cancelled = false;
                ui.horizontal(|ui| {
                    cancelled = action_button(ui, tr!("取消", "Cancel"), true, false).clicked();
                    accepted = action_button(ui, tr!("开始卸载", "Uninstall"), true, true).clicked();
                });
                (accepted, cancelled)
            });
            if modal.inner.0 {
                self.confirm = None;
                match action {
                    Confirm::Uninstall(app) => self.start(
                        ctx,
                        tr!(
                            "正在等候原卸载程序退出…",
                            "Waiting for the registered uninstaller…"
                        ),
                        move || {
                            let mut report =
                                batch::run(vec![app.clone()], &AtomicBool::new(false), |_| {});
                            let result = if !report.succeeded.is_empty() {
                                Ok(())
                            } else {
                                Err(report
                                    .failure
                                    .take()
                                    .map(|(_, reason)| reason)
                                    .unwrap_or_else(|| {
                                        tr!("未能确认卸载完成。", "Removal could not be verified.")
                                            .into()
                                    }))
                            };
                            ResultEvent::Uninstall(app, result)
                        },
                    ),
                    Confirm::Batch { queue, .. } => {
                        let cancel = Arc::new(AtomicBool::new(false));
                        let progress = Arc::new(Mutex::new((0, String::new())));
                        self.batch_report = None;
                        self.queue_run = Some(QueueRun {
                            cancel: cancel.clone(),
                            progress: progress.clone(),
                            total: queue.len(),
                        });
                        let repaint = ctx.clone();
                        self.start(
                            ctx,
                            tr!("正在批量卸载…", "Uninstalling selected apps…"),
                            move || {
                                let report = batch::run(queue, &cancel, |app| {
                                    if let Ok(mut p) = progress.lock() {
                                        p.0 += 1;
                                        p.1.clone_from(&app.name);
                                    }
                                    repaint.request_repaint();
                                });
                                ResultEvent::Batch(report)
                            },
                        );
                    }
                }
            } else if modal.inner.1 || modal.should_close() {
                self.confirm = None;
            }
        }
    }
}

fn show_batch_result(ui: &mut egui::Ui, report: &batch::BatchResult) {
    egui::ScrollArea::vertical()
        .max_height(330.)
        .show(ui, |ui| {
            for app in &report.succeeded {
                ui.label(trf!("已确认移除 · {}", "Removal verified · {}", app.name));
            }
            if let Some((app, reason)) = &report.failure {
                ui.label(
                    RichText::new(trf!(
                        "在 {} 处停止：{}",
                        "Stopped at {}: {}",
                        app.name,
                        reason
                    ))
                    .color(RED),
                );
            }
            for app in &report.remaining {
                ui.label(
                    RichText::new(trf!("未执行 · {}", "Not started · {}", app.name)).color(MUTED),
                );
            }
        });
}

const APP_ROW_HEIGHT: f32 = 54.;
const APP_DETAIL_HEIGHT: f32 = 144.;
const APP_DETAIL_GAP: f32 = 8.;

fn table_columns(width: f32) -> [f32; 6] {
    // Checkbox, name, type, status, estimated size, and installed.
    let leading = 28.;
    let trailing = [67., 107., 83., 103.];
    let name = (width - leading - trailing.iter().sum::<f32>()).max(125.);
    [
        leading,
        name,
        trailing[0],
        trailing[1],
        trailing[2],
        trailing[3],
    ]
}
fn draw_text(
    ui: &egui::Ui,
    p: &egui::Painter,
    at: egui::Pos2,
    value: &str,
    size: f32,
    color: Color32,
    width: f32,
) {
    let mut job = egui::text::LayoutJob::simple(
        value.to_owned(),
        FontId::proportional(size),
        color,
        width.max(12.),
    );
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(at, galley, color);
}
fn table_header(
    ui: &mut egui::Ui,
    cols: &[f32; 6],
    sort: &mut Sort,
    shown: &[&AppEntry],
    checked: &mut HashSet<String>,
) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(cols.iter().sum(), 32.), Sense::hover());
    ui.painter_at(rect).rect_filled(rect, 5, TABLE_HEAD);
    let mut x = rect.left() + 7.;
    let mut all = !shown.is_empty() && shown.iter().all(|a| checked.contains(&a.id));
    let select_rect =
        egui::Rect::from_min_size(egui::pos2(x, rect.top() + 5.), egui::vec2(22., 22.));
    if ui
        .put(select_rect, egui::Checkbox::without_text(&mut all))
        .on_hover_text(tr!(
            "勾选当前筛选结果，用于批量卸载",
            "Select filtered apps for batch uninstall"
        ))
        .changed()
    {
        for a in shown {
            if all {
                checked.insert(a.id.clone());
            } else {
                checked.remove(&a.id);
            }
        }
    }
    x += cols[0];
    for (i, (title, key)) in [
        (tr!("名称", "Name"), Some(Sort::Name)),
        (tr!("类型", "Type"), None),
        (tr!("状态", "Status"), None),
        (tr!("估算大小", "Est. size"), Some(Sort::Size)),
        (tr!("安装日期", "Installed"), Some(Sort::Date)),
    ]
    .into_iter()
    .enumerate()
    {
        let w = cols[i + 1];
        if let Some(k) = key {
            let active = sort.column() == k;
            let label = if active {
                if sort.ascending() {
                    format!("{title} ↑")
                } else {
                    format!("{title} ↓")
                }
            } else {
                title.to_owned()
            };
            let r =
                egui::Rect::from_min_size(egui::pos2(x - 3., rect.top()), egui::vec2(w - 6., 30.));
            let response = ui.interact(r, ui.id().with(("sort-col", i)), Sense::click());
            if response.hovered() || response.is_pointer_button_down_on() {
                ui.painter().rect_filled(r, 5, if response.is_pointer_button_down_on() {
                    BLUE_BG
                } else {
                    BG
                });
            }
            if response.has_focus() {
                ui.painter().rect_stroke(r.shrink(1.), 5, Stroke::new(1.5_f32, BLUE),
                    egui::StrokeKind::Inside);
            }
            draw_text(
                ui,
                ui.painter(),
                egui::pos2(x, rect.top() + 8.),
                &label,
                12.,
                if active { BLUE } else { MUTED },
                w - 9.,
            );
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
            if response.clicked() {
                *sort = sort.after_click(k);
            }
        } else {
            draw_text(
                ui,
                ui.painter(),
                egui::pos2(x, rect.top() + 8.),
                title,
                12.,
                MUTED,
                w - 9.,
            );
        }
        x += w;
    }
}
fn review_modal(id: &str) -> egui::Modal {
    egui::Modal::new(egui::Id::new(id))
        .backdrop_color(Color32::from_black_alpha(82))
        .frame(
            Frame::new()
                .fill(WHITE)
                .corner_radius(13)
                .stroke(Stroke::new(1_f32, LINE))
                .inner_margin(Margin::same(18))
                .shadow(egui::Shadow {
                    offset: [0, 6],
                    blur: 18,
                    spread: 0,
                    color: Color32::from_black_alpha(30),
                }),
        )
}

fn paint_chevron(p: &egui::Painter, center: egui::Pos2, up: bool, color: Color32) {
    let direction = if up { -1. } else { 1. };
    p.line(
        vec![
            center + Vec2::new(-4., -2. * direction),
            center + Vec2::new(0., 2. * direction),
            center + Vec2::new(4., -2. * direction),
        ],
        Stroke::new(1.4_f32, color),
    );
}

fn uninstall_sidebar_label(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 41.), Sense::hover());
    let p = ui.painter();
    paint_gradient(
        p,
        rect,
        9.,
        Color32::from_rgb(34, 84, 156),
        Color32::from_rgb(47, 115, 201),
        Vec2::new(0.8, 0.2),
    );
    p.rect_stroke(
        rect,
        9,
        Stroke::new(1_f32, Color32::from_white_alpha(62)),
        egui::StrokeKind::Inside,
    );
    let center = rect.left_center() + Vec2::new(17., 0.);
    let mark = egui::Rect::from_center_size(center, Vec2::splat(13.));
    let edge = Stroke::new(1.45_f32, WHITE);
    p.rect_stroke(mark, 2, edge, egui::StrokeKind::Inside);
    p.hline(mark.x_range().shrink(1.), mark.top() + 4., edge);
    p.text(
        rect.left_center() + Vec2::new(33., 0.),
        egui::Align2::LEFT_CENTER,
        tr!("应用卸载", "Uninstaller"),
        FontId::proportional(14.),
        WHITE,
    );
}

fn mixed_color(start: Color32, end: Color32, amount: f32) -> Color32 {
    let blend = |a: u8, b: u8| ((a as f32) * (1. - amount) + (b as f32) * amount).round() as u8;
    Color32::from_rgb(
        blend(start.r(), end.r()),
        blend(start.g(), end.g()),
        blend(start.b(), end.b()),
    )
}

fn paint_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    start: Color32,
    end: Color32,
    direction: Vec2,
) {
    if !rect.is_positive() || !rect.is_finite() {
        return;
    }
    let radius = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    let mut mesh = egui::Mesh::default();
    let color = |point: egui::Pos2| {
        let t = direction.x * (point.x - rect.left()) / rect.width()
            + direction.y * (point.y - rect.top()) / rect.height();
        mixed_color(start, end, t.clamp(0., 1.))
    };
    if radius < 0.5 {
        for point in [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ] {
            mesh.colored_vertex(point, color(point));
        }
        for (a, b, c) in [(0, 1, 2), (0, 2, 3)] {
            mesh.add_triangle(a, b, c);
        }
    } else {
        mesh.colored_vertex(rect.center(), color(rect.center()));
        let corners = [
            rect.right_top() + Vec2::new(-radius, radius),
            rect.right_bottom() + Vec2::new(-radius, -radius),
            rect.left_bottom() + Vec2::new(radius, -radius),
            rect.left_top() + Vec2::new(radius, radius),
        ];
        let steps = 8;
        for (index, center) in corners.into_iter().enumerate() {
            for step in 0..=steps {
                let angle =
                    (index as f32 - 1. + step as f32 / steps as f32) * std::f32::consts::FRAC_PI_2;
                let point = center + Vec2::new(angle.cos(), angle.sin()) * radius;
                mesh.colored_vertex(point, color(point));
            }
        }
        let perimeter = (4 * (steps + 1)) as u32;
        for i in 1..=perimeter {
            mesh.add_triangle(0, i, if i == perimeter { 1 } else { i + 1 });
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn workspace_gradient(ui: &egui::Ui) {
    paint_gradient(
        ui.painter(),
        ui.max_rect().expand(10.),
        0.,
        BG,
        CANVAS_LOW,
        Vec2::new(0.25, 0.75),
    );
}

// All text actions share this geometry and state implementation. Compact
// toolbar, filters and danger menu entries have distinct roles, not ad-hoc
// widget styling. The visual emphasis never changes click eligibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ButtonRole {
    Primary,
    Secondary,
    Compact,
    Filter { selected: bool },
    #[cfg(any(windows, test))]
    DangerMenu,
}

fn button_size(role: ButtonRole, text_width: f32) -> Vec2 {
    match role {
        ButtonRole::Primary | ButtonRole::Secondary =>
            Vec2::new((text_width + 28.).max(94.), 36.),
        ButtonRole::Compact => Vec2::new(text_width + 20., 29.),
        ButtonRole::Filter { .. } => Vec2::new(text_width + 20., 29.),
        #[cfg(any(windows, test))]
        ButtonRole::DangerMenu => Vec2::new((text_width + 20.).max(94.), 29.),
    }
}

fn styled_button(ui: &mut egui::Ui, text: &str, enabled: bool, role: ButtonRole) -> egui::Response {
    let primary = role == ButtonRole::Primary;
    let compact = !matches!(role, ButtonRole::Primary | ButtonRole::Secondary);
    let selected = matches!(role, ButtonRole::Filter { selected: true });
    #[cfg(any(windows, test))]
    let danger = role == ButtonRole::DangerMenu;
    #[cfg(not(any(windows, test)))]
    let danger = false;
    let font = FontId::proportional(if compact { 12. } else { 14. });
    let label = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), INK);
    let size = button_size(role, label.size().x);
    let (rect, response) = ui.add_enabled_ui(enabled, |ui| {
        ui.allocate_exact_size(size, Sense::click())
    }).inner;
    let enabled = response.enabled();
    let pressed = enabled && response.is_pointer_button_down_on();
    let hovered = enabled && response.hovered();
    let focused = enabled && response.has_focus();
    let radius = if compact { 8 } else { 9 };
    let p = ui.painter().with_clip_rect(rect);
    let ink = if !enabled { MUTED } else if primary { WHITE } else if danger {
        RED
    } else if selected || hovered || pressed { BLUE } else if compact { MUTED } else { INK };
    if primary && enabled {
        let (start, end) = if pressed {
            (ACTION_HIGH, BLUE)
        } else if hovered {
            // Slightly darker than the old hover end: white text >= 4.5:1.
            (ACTION_LOW, Color32::from_rgb(50, 115, 214))
        } else {
            (ACTION_HIGH, ACTION_LOW)
        };
        paint_gradient(&p, rect, 9., start, end, Vec2::new(0.82, 0.18));
        button_light::paint(ui, &response, rect);
    } else {
        let fill = if !enabled { TABLE_HEAD }
        else if danger && (hovered || pressed) { Color32::from_rgb(253, 233, 237) }
        else if pressed { BLUE_BG }
        else if selected || hovered { BLUE_BG }
        else { WHITE };
        let border = if !enabled { LINE }
        else if danger && (hovered || pressed) { RED }
        else if pressed || hovered { BLUE }
        else if selected { Color32::from_rgb(166, 199, 239) }
        else { LINE };
        p.rect_filled(rect, radius, fill);
        p.rect_stroke(rect, radius, Stroke::new(if pressed { 1.5 } else { 1. }, border),
            egui::StrokeKind::Inside);
    }
    if focused {
        p.rect_stroke(rect.shrink(1.), radius - 1, Stroke::new(1.5_f32, if primary { WHITE } else { BLUE }),
            egui::StrokeKind::Inside);
    }
    let galley = p.layout_no_wrap(text.to_owned(), font, ink);
    p.galley(rect.center() - galley.size() * 0.5, galley, ink);
    response.widget_info(|| if matches!(role, ButtonRole::Filter { .. }) {
        egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, enabled, selected, text)
    } else {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text)
    });
    response
}

fn action_button(ui: &mut egui::Ui, text: &str, enabled: bool, primary: bool) -> egui::Response {
    styled_button(ui, text, enabled, if primary { ButtonRole::Primary } else { ButtonRole::Secondary })
}

fn compact_action(ui: &mut egui::Ui, text: &str, enabled: bool) -> egui::Response {
    styled_button(ui, text, enabled, ButtonRole::Compact)
}

#[cfg(any(windows, test))]
fn action_menu(response: &egui::Response, render: impl FnOnce(&mut egui::Ui)) {
    egui::Popup::menu(response).show(render);
}

pub(crate) fn panel_search(
    ui: &mut egui::Ui,
    query: &mut String,
    hint: &str,
    width: f32,
) -> egui::Response {
    let search = Frame::new()
        .fill(TABLE_HEAD)
        .stroke(Stroke::new(1_f32, LINE))
        .corner_radius(9)
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (mark, _) = ui.allocate_exact_size(Vec2::new(13., 15.), Sense::hover());
                let center = mark.center() - Vec2::new(0.8, 0.8);
                let line = Stroke::new(1.2_f32, MUTED);
                ui.painter().circle_stroke(center, 4.3, line);
                ui.painter().line_segment(
                    [center + Vec2::new(3., 3.), center + Vec2::new(5.6, 5.6)],
                    line,
                );
                ui.add(
                    egui::TextEdit::singleline(query)
                        .frame(false)
                        .margin(Margin::ZERO)
                        .desired_width((width - 39.).max(62.))
                        .hint_text(hint),
                )
            })
            .inner
        });
    if search.inner.has_focus() {
        ui.painter().rect_stroke(search.response.rect, 9, Stroke::new(1.5_f32, BLUE),
            egui::StrokeKind::Inside);
    }
    search.inner
}

fn detail_card(ui: &mut egui::Ui, content: impl FnOnce(&mut egui::Ui)) {
    Frame::new()
        .fill(WHITE)
        .stroke(Stroke::new(1_f32, LINE))
        .corner_radius(11)
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            content(ui);
        });
}

fn status_colors(state: Filter) -> (Color32, Color32) {
    match state {
        Filter::Direct => (
            Color32::from_rgb(15, 100, 71),
            Color32::from_rgb(226, 247, 238),
        ),
        Filter::Running => (BLUE, BLUE_BG),
        Filter::Admin => (
            Color32::from_rgb(122, 69, 15),
            Color32::from_rgb(255, 242, 217),
        ),
        _ => (MUTED, TABLE_HEAD),
    }
}

fn paint_app_icon(
    p: &egui::Painter,
    mark: egui::Rect,
    icon: Option<&egui::TextureHandle>,
    selected: bool,
) {
    if let Some(icon) = icon {
        p.rect_filled(mark, 8, BG);
        p.image(
            icon.id(),
            mark.shrink(3.),
            egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.)),
            WHITE,
        );
    } else {
        p.rect_filled(mark, 7, if selected { BLUE } else { BLUE_BG });
        for (x, y) in [(-5., -5.), (4., -5.), (-5., 4.), (4., 4.)] {
            p.rect_filled(
                egui::Rect::from_center_size(mark.center() + Vec2::new(x, y), Vec2::splat(6.)),
                1.5,
                if selected { WHITE } else { BLUE },
            );
        }
    }
}

fn app_row(
    ui: &mut egui::Ui,
    cols: &[f32; 6],
    app: &AppEntry,
    meta: Option<&AppMeta>,
    icon: Option<&egui::TextureHandle>,
    selected: bool,
    checked: bool,
    from_folder: bool,
    shared_size: Option<u64>,
) -> (bool, bool) {
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(cols.iter().sum(), APP_ROW_HEIGHT),
        Sense::hover(),
    );
    let check = egui::Rect::from_min_size(
        egui::pos2(rect.left() + 7., rect.center().y - 11.),
        egui::vec2(22., 22.),
    );
    let data_rect =
        egui::Rect::from_min_max(egui::pos2(rect.left() + cols[0], rect.top()), rect.max);
    let response = ui.interact(data_rect, ui.id().with("select-row"), Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            &app.name,
        )
    });
    let p = ui.painter_at(rect);
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1_f32, LINE),
    );
    if selected || response.hovered() || checked {
        p.rect_filled(rect, 5, if selected || checked { BLUE_BG } else { BG });
        if selected {
            p.rect_filled(
                egui::Rect::from_min_size(
                    rect.left_top() + Vec2::new(0., 4.),
                    Vec2::new(3., rect.height() - 8.),
                ),
                1,
                BLUE,
            );
        }
    }
    if response.has_focus() {
        p.rect_stroke(
            data_rect,
            7,
            Stroke::new(1.5_f32, BLUE),
            egui::StrokeKind::Inside,
        );
    }
    let mut checked = checked;
    let toggled = ui
        .put(check, egui::Checkbox::without_text(&mut checked))
        .on_hover_text(tr!(
            "勾选此应用，用于批量卸载",
            "Select this app for batch uninstall"
        ))
        .changed();
    let left = rect.left() + cols[0] + 7.;
    let mark = egui::Rect::from_min_size(
        egui::pos2(left, rect.center().y - 15.),
        egui::vec2(30., 30.),
    );
    paint_app_icon(&p, mark, icon, selected);
    draw_text(
        ui,
        &p,
        egui::pos2(left + 38., rect.top() + 5.),
        &app.name,
        14.,
        INK,
        cols[1] - 42.,
    );
    let sub = if app.version.trim().is_empty() {
        display(&app.publisher).to_owned()
    } else {
        trf!(
            "{} · 版本 {}",
            "{} · v{}",
            display(&app.publisher),
            app.version
        )
    };
    draw_text(
        ui,
        &p,
        egui::pos2(left + 38., rect.top() + 24.),
        &sub,
        11.,
        MUTED,
        cols[1] - 42.,
    );
    let mut x = left + cols[1];
    let state = status(app, meta);
    let (status_ink, status_bg) = status_colors(state);
    let fields = [
        (kind_label(app, meta).to_owned(), MUTED),
        (state.label().to_owned(), status_ink),
        (
            format_size(app.size_kib.or(shared_size)),
            if shared_size.is_some() { BLUE } else { INK },
        ),
        (short_install_date(&app.install_date), MUTED),
    ];
    for (i, (value, color)) in fields.iter().enumerate() {
        let w = cols[i + 2];
        if i == 1 {
            let font = FontId::proportional(11.);
            let galley = ui.fonts_mut(|f| f.layout_no_wrap(value.clone(), font, *color));
            let badge = egui::Rect::from_min_size(
                egui::pos2(x - 2., rect.center().y - 10.),
                Vec2::new((galley.size().x + 12.).min(w - 5.), 20.),
            );
            p.rect_filled(badge, 10, status_bg);
            p.with_clip_rect(badge.shrink2(Vec2::new(3., 0.))).galley(
                badge.left_center() + Vec2::new(6., -galley.size().y / 2.),
                galley,
                *color,
            );
        } else {
            draw_text(
                ui,
                &p,
                egui::pos2(x, rect.top() + 14.),
                value,
                12.,
                *color,
                w - 9.,
            );
        }
        x += w;
    }
    let response = response.on_hover_text(trf!(
        "{} · {}{}\n安装日期：{}\n大小：{}",
        "{} · {}{}\nInstalled: {}\nSize: {}",
        app.name,
        state.label(),
        if icon.is_none() {
            tr!(" · 通用图标", " · Generic icon")
        } else {
            ""
        },
        show_date(&app.install_date),
        if let Some(kib) = shared_size {
            trf!(
                "{} · 共享安装目录，只计入总大小一次",
                "{} · Shared install folder; counted once in the total",
                format_size(Some(kib))
            )
        } else {
            size_tooltip(app.size_kib, from_folder, app.size_from_steam_manifest)
        },
    ));
    (response.clicked(), toggled)
}
fn usage_source(source: &str) -> &str {
    match source {
        s if s.contains("快捷方式") => tr!(
            "Windows 资源管理器 · 快捷方式",
            "Windows Explorer · shortcut"
        ),
        s if s.contains("UserAssist") => tr!("Windows 资源管理器", "Windows Explorer"),
        s if s.contains("执行记录") => tr!(
            "Windows 执行记录（不一定是手动打开）",
            "Windows execution record (not necessarily opened manually)"
        ),
        s if s.contains("进程启动") => tr!(
            "当前会话的运行进程启动时间",
            "Running process start time in this session"
        ),
        _ => source,
    }
}

fn short_install_date(date: &str) -> String {
    match date.split_once('（') {
        Some((date, note)) if note.contains("估算") => trf!("约 {}", "~ {}", date),
        Some((date, _)) => date.into(),
        None => show_date(date),
    }
}

fn show_date(date: &str) -> String {
    if date.len() == 8 && date.bytes().all(|c| c.is_ascii_digit()) {
        format!("{}/{}/{}", &date[..4], &date[4..6], &date[6..])
    } else if date.trim().is_empty() {
        tr!("未知", "Unknown").into()
    } else if let Some((day, note)) = date.split_once('（') {
        let readable = match note.trim_end_matches('）') {
            "安装/维护" => tr!("安装/维护", "installed or serviced"),
            "注册表估算" => tr!("注册表估算", "registry estimate"),
            "安装/更新" => tr!("安装/更新", "installed or updated"),
            "包目录估算" => tr!("包目录估算", "package folder estimate"),
            _ => return date.into(),
        };
        trf!("{}（{}）", "{} ({})", day, readable)
    } else {
        date.into()
    }
}

fn matches_search(app: &AppEntry, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    needle.is_empty()
        || [&app.name, &app.publisher, &app.version]
            .into_iter()
            .any(|field| field.to_lowercase().contains(&needle))
}

fn display(s: &str) -> &str {
    if s.trim().is_empty() { "—" } else { s }
}
fn kind_label(app: &AppEntry, meta: Option<&AppMeta>) -> &'static str {
    if meta.is_some_and(|m| m.system) {
        tr!("系统", "System")
    } else if app.kind == AppKind::Store {
        tr!("商店", "Store")
    } else {
        tr!("普通", "Desktop")
    }
}
fn size_tooltip(kib: Option<u64>, from_folder: bool, from_steam_manifest: bool) -> String {
    match kib {
        Some(_) if from_folder => trf!(
            "{} · 目录估算（不是可释放空间）",
            "{} · Folder estimate (not reclaimable space)",
            format_size(kib)
        ),
        Some(_) if from_steam_manifest => trf!(
            "{} · Steam 清单估算（不是可释放空间）",
            "{} · Steam manifest estimate (not reclaimable space)",
            format_size(kib)
        ),
        Some(_) => trf!(
            "{} · 安装器登记",
            "{} · Reported by installer",
            format_size(kib)
        ),
        None => tr!("未知", "Unknown").into(),
    }
}

fn format_size(kib: Option<u64>) -> String {
    match kib {
        None => "—".to_owned(),
        Some(n) if n >= 1_048_576 => format!("{:.2} GiB", n as f64 / 1_048_576.),
        Some(n) if n >= 1024 => format!("{:.1} MiB", n as f64 / 1024.),
        Some(n) => format!("{n} KiB"),
    }
}

fn detailed_inventory() -> Result<Inventory, String> {
    let (apps, warnings) = platform_inventory()?;
    #[cfg(windows)]
    let usage = app_usage::annotate(&apps);
    let mut meta = HashMap::new();
    #[allow(unused_mut)]
    let mut icons = HashMap::new();
    for (i, app) in apps.iter().enumerate() {
        #[cfg(windows)]
        {
            let u = usage.get(&app.id);
            let (system, admin) = windows::presentation_flags(app);
            meta.insert(
                app.id.clone(),
                AppMeta {
                    system,
                    admin,
                    running: u.is_some_and(|u| u.running),
                    last_used: u.and_then(|u| u.last_used.clone()),
                    source: u.and_then(|u| u.source),
                },
            );
            if i < 750
                && let Some(pixels) = app_icon::load(app)
            {
                icons.insert(app.id.clone(), pixels);
            }
        }
        #[cfg(not(windows))]
        {
            meta.insert(
                app.id.clone(),
                AppMeta {
                    system: i == 5,
                    admin: i == 6,
                    running: i == 0,
                    last_used: match i {
                        0 => Some("2026/12/20 14:26".into()),
                        1 => Some("2026/12/19 19:45".into()),
                        2 => Some("2026/12/16 16:12".into()),
                        _ => None,
                    },
                    source: (i < 3).then_some(tr!("示例数据", "Sample data")),
                },
            );
        }
    }
    Ok(Inventory {
        apps,
        warnings,
        meta,
        icons,
    })
}

#[cfg(windows)]
fn platform_inventory() -> Result<(Vec<AppEntry>, Vec<String>), String> {
    windows::inventory_with_warnings()
}
#[cfg(windows)]
fn platform_uninstall(app: &AppEntry) -> Result<(), String> {
    windows::uninstall(app)
}
#[cfg(windows)]
fn open_folder(path: &std::path::Path) -> Result<(), String> {
    let full = path.canonicalize().map_err(|e| e.to_string())?;
    if !full.is_dir() {
        return Err("The folder no longer exists.".into());
    }
    let explorer = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("explorer.exe");
    std::process::Command::new(explorer)
        .arg(full)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}
#[cfg(not(windows))]
fn platform_inventory() -> Result<(Vec<AppEntry>, Vec<String>), String> {
    Ok((
        [
            (
                "Audio Workbench",
                "Shore Audio",
                "2.8.1",
                "20261216",
                Some(104_768),
                AppKind::Desktop,
            ),
            (
                "Code Studio",
                "Sample Publisher",
                "1.94.2",
                "20261128",
                Some(243_880),
                AppKind::Desktop,
            ),
            (
                "Image Lab",
                "Rill Workshop",
                "0.8.2",
                "20261212",
                Some(53_120),
                AppKind::Desktop,
            ),
            (
                "Notebook Reader",
                "Sample Publisher",
                "4.1",
                "20261217",
                None,
                AppKind::Store,
            ),
            (
                "Signal Viewer",
                "Demo Labs",
                "5.8.0",
                "20261103",
                Some(48_154),
                AppKind::Desktop,
            ),
            (
                "Weather Board",
                "Demo Labs",
                "6.0",
                "20261028",
                None,
                AppKind::Store,
            ),
            (
                "Workspace Tools",
                "Example Tools",
                "1.6",
                "20261201",
                Some(413_058),
                AppKind::Desktop,
            ),
        ]
        .into_iter()
        .enumerate()
        .map(
            |(i, (name, publisher, version, install_date, size_kib, kind))| AppEntry {
                id: i.to_string(),
                name: name.into(),
                publisher: publisher.into(),
                version: version.into(),
                install_date: install_date.into(),
                size_kib,
                size_from_steam_manifest: false,
                kind,
                install_location: None,
                uninstall: if i == 5 {
                    None
                } else if kind == AppKind::Store {
                    Some(core::UninstallSpec::Store("synthetic demo".into()))
                } else {
                    Some(core::UninstallSpec::Desktop("synthetic demo".into()))
                },
            },
        )
        .collect(),
        Vec::new(),
    ))
}
#[cfg(not(windows))]
fn platform_uninstall(_: &AppEntry) -> Result<(), String> {
    Err("Available on Windows only.".into())
}
#[cfg(not(windows))]
fn open_folder(_: &std::path::Path) -> Result<(), String> {
    Err("Available on Windows only.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(not(windows))]
    fn a_shared_directory_is_visible_twice_but_only_counted_once() {
        use app_size::Attribution;
        let ctx = egui::Context::default();
        let mut ui = LastTrace::new(&ctx);
        ui.apps = platform_inventory()
            .unwrap()
            .0
            .into_iter()
            .take(2)
            .collect();
        for app in &mut ui.apps {
            app.size_kib = None;
        }
        let first = ui.apps[0].id.clone();
        let second = ui.apps[1].id.clone();
        ui.apply_folder_result(first, 1234, Attribution::SharedCounted);
        ui.apply_folder_result(second, 1234, Attribution::SharedReference);
        assert_eq!(ui.shown_size(&ui.apps[0]), Some(1234));
        assert_eq!(ui.shown_size(&ui.apps[1]), Some(1234));
        assert_eq!(
            ui.apps.iter().filter_map(|app| app.size_kib).sum::<u64>(),
            1234
        );
        let _ = Attribution::Independent;
    }

    #[test]
    fn toolbar_shows_only_the_three_uninstall_filters() {
        assert!(FILTERS == [Filter::All, Filter::Direct, Filter::Blocked]);
        assert!(!FILTERS.contains(&Filter::Admin));
        assert!(!FILTERS.contains(&Filter::Running));
    }

    #[test]
    fn size_header_toggles_and_keeps_unknown_sizes_last() {
        let descending = Sort::Name.after_click(Sort::Size);
        assert!(descending == Sort::Size && !descending.ascending());
        let ascending = descending.after_click(Sort::Size);
        assert!(ascending == Sort::SizeAscending && ascending.ascending());
        assert!(ascending.column() == Sort::Size);
        assert!(ascending.after_click(Sort::Size) == Sort::Size);
        assert!(ascending.after_click(Sort::Date) == Sort::Date);

        for (sort, expected) in [
            (ascending, [Some(10), Some(500), Some(1024), None, None]),
            (descending, [Some(1024), Some(500), Some(10), None, None]),
        ] {
            let mut values = [None, Some(500), Some(10), None, Some(1024)];
            values.sort_by(|a, b| compare_sizes(*a, *b, sort.ascending()));
            assert_eq!(values, expected);
        }
    }

    #[test]
    fn compact_table_has_six_columns_and_fills_the_inventory_width() {
        for available in [620., 940., 1170.] {
            let cols = table_columns(available);
            assert_eq!(cols.len(), 6);
            assert_eq!(cols.into_iter().sum::<f32>(), available);
        }
    }

    #[test]
    fn compact_button_places_its_text_in_the_center() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let mut hit_box = None;
        let output = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    hit_box = Some(action_button(ui, "Uninstall", true, true).rect);
                });
            });
        });
        let label = output
            .shapes
            .iter()
            .find_map(|entry| {
                let egui::Shape::Text(text) = &entry.shape else {
                    return None;
                };
                (text.galley.job.text == "Uninstall")
                    .then(|| text.pos.x + text.galley.rect.width() / 2.0)
            })
            .expect("rendered action text");
        let rect = hit_box.expect("rendered hit box");
        assert!(
            (label - rect.center().x).abs() <= 2.0,
            "label {label} vs {}",
            rect.center().x
        );
    }

    // Exercise the actual shared egui widget, not mocked layout math.
    #[test]
    fn shared_button_roles_align_and_keep_disabled_inert() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let roles = [
            ButtonRole::Primary,
            ButtonRole::Secondary,
            ButtonRole::Compact,
            ButtonRole::Filter { selected: true },
            ButtonRole::Filter { selected: false },
            ButtonRole::DangerMenu,
        ];
        let labels = ["Uninstall", "Open folder", "Clear", "All 290", "Unavailable 175", "Force removal…"];
        let mut rects = Vec::new();
        let draw = |ctx: &egui::Context, rects: &mut Vec<egui::Rect>, hovered: &mut bool,
                    clicked: &mut bool| {
            rects.clear();
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.horizontal(|ui| {
                    for (i, role) in roles.iter().enumerate() {
                        let response = styled_button(ui, labels[i], i != 4, *role);
                        assert_eq!(response.enabled(), i != 4);
                        if i == 4 {
                            *clicked |= response.clicked();
                        }
                        if i == 1 {
                            *hovered |= response.hovered();
                        }
                        rects.push(response.rect);
                    }
                });
            });
        };
        let mut hovered = false;
        let mut clicked = false;
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(900., 500.))),
            ..Default::default()
        };
        let out = ctx.run(input(), |ctx| draw(ctx, &mut rects, &mut hovered, &mut clicked));
        assert_eq!(rects.len(), roles.len());
        for (i, role) in roles.iter().enumerate() {
            let rect = rects[i];
            assert_eq!(rect.height(), button_size(*role, 0.).y);
            if i > 0 {
                assert!(rects[i - 1].right() < rect.left(), "action buttons overlap");
            }
            let text = out.shapes.iter().find_map(|entry| {
                let egui::Shape::Text(text) = &entry.shape else { return None };
                (text.galley.job.text == labels[i]).then_some(text)
            }).expect("rendered shared action label");
            let center = text.pos + text.galley.rect.size() * 0.5;
            assert!((center.x - rect.center().x).abs() <= 2.0);
            assert!((center.y - rect.center().y).abs() <= 2.0);
        }
        let secondary = rects[1].center();
        let disabled = rects[4].center();
        let mut move_input = input();
        move_input.events = vec![egui::Event::PointerMoved(secondary)];
        let _ = ctx.run(move_input, |ctx| draw(ctx, &mut rects, &mut hovered, &mut clicked));
        assert!(hovered);
        for pressed in [true, false] {
            let mut click = input();
            click.events = vec![
                egui::Event::PointerMoved(disabled),
                egui::Event::PointerButton {
                    pos: disabled, button: egui::PointerButton::Primary,
                    pressed, modifiers: egui::Modifiers::NONE,
                },
            ];
            let _ = ctx.run(click, |ctx| draw(ctx, &mut rects, &mut hovered, &mut clicked));
        }
        assert!(!clicked, "disabled action dispatched");
    }

    #[test]
    fn shared_button_keyboard_dispatch_once() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let mut rect = egui::Rect::NOTHING;
        let mut reference = None;
        let mut clicks = 0;
        let mut draw = |input: egui::RawInput, focus: bool| {
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = styled_button(ui, "Apply", true, ButtonRole::Primary);
                    rect = response.rect;
                    if focus {
                        response.request_focus();
                    }
                    if let Some(id) = reference {
                        assert_eq!(response.id, id, "unstable action widget identity");
                    } else {
                        reference = Some(response.id);
                    }
                    clicks += usize::from(response.clicked());
                });
            })
        };
        let _ = draw(egui::RawInput::default(), true);
        // Focus is acquired by a real egui response, then issue actual key
        // events; this does not launch any business action.
        let mut key = egui::RawInput::default();
        key.events.push(egui::Event::Key {
            key: egui::Key::Enter, physical_key: Some(egui::Key::Enter),
            pressed: true, repeat: false, modifiers: egui::Modifiers::NONE,
        });
        let _ = draw(key, false);
        drop(draw);
        assert_eq!(clicks, 1);
        // Verify the control had a sensible hitbox without touching OS apps.
        assert!(rect.is_positive());
    }

    #[test]
    fn shared_more_menu_opens_and_selects_preview_once() {
        use egui::{Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let mut more = egui::Rect::NOTHING;
        let mut entry = None;
        let mut requested = 0;
        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(900., 500.))),
            ..Default::default()
        };
        let render = |input: egui::RawInput, more: &mut egui::Rect,
                      entry: &mut Option<egui::Rect>, requested: &mut usize| {
            ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let button = action_button(ui, "More", true, false);
                    *more = button.rect;
                    *entry = None;
                    action_menu(&button, |ui| {
                        let preview = styled_button(ui, "Force removal…", true, ButtonRole::DangerMenu);
                        *entry = Some(preview.rect);
                        if preview.clicked() {
                            *requested += 1; // preview only; never run a destructive operation
                            ui.close();
                        }
                    });
                });
            })
        };
        let _ = render(raw(), &mut more, &mut entry, &mut requested);
        let click = |pos, pressed| {
            let mut input = raw();
            input.events = vec![
                Event::PointerMoved(pos),
                Event::PointerButton { pos, button: PointerButton::Primary, pressed,
                    modifiers: Modifiers::NONE },
            ];
            input
        };
        let pos = more.center();
        for press in [true, false] {
            let _ = render(click(pos, press), &mut more, &mut entry, &mut requested);
        }
        let _ = render(raw(), &mut more, &mut entry, &mut requested);
        let pos = entry.expect("opened real egui menu").center();
        for press in [true, false] {
            let _ = render(click(pos, press), &mut more, &mut entry, &mut requested);
        }
        assert_eq!(requested, 1);
        let _ = render(raw(), &mut more, &mut entry, &mut requested);
        assert!(entry.is_none());
    }

    #[cfg(not(windows))]
    #[test]
    fn cancel_leftover_review_discards_selection_without_a_worker() {
        i18n::set_test_language(false);
        let ctx = egui::Context::default();
        let mut app = LastTrace::new(&ctx);
        app.rx = None;
        let fixture = platform_inventory().unwrap().0.into_iter().next().unwrap();
        app.scan = Some(cleanup::Review {
            app_count: 1,
            candidates: vec![cleanup::Candidate {
                app: fixture,
                path: PathBuf::from("fixture/no-real-files"),
                selected: true,
            }],
            note: None,
        });
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1100., 650.),
            )),
            ..Default::default()
        };
        let _ = ctx.run(input(), |ctx| app.render(ctx));
        let _ = ctx.run(input(), |ctx| app.render(ctx));
        let mut escape = input();
        escape.events.push(egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: Some(egui::Key::Escape),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        let _ = ctx.run(escape, |ctx| app.render(ctx));
        assert!(app.scan.is_none() && app.rx.is_none() && app.cleanup_outcome.is_none());
    }

    #[test]
    #[cfg(not(windows))]
    fn estimates_fill_only_missing_rows_and_keep_source_for_tooltips() {
        let ctx = egui::Context::default();
        let mut ui = LastTrace::new(&ctx);
        ui.apps = platform_inventory().unwrap().0;
        assert!(ui.apps.len() >= 2);
        ui.apps[0].size_kib = Some(777);
        ui.apps[1].size_kib = None;
        let first = ui.apps[0].id.clone();
        let second = ui.apps[1].id.clone();
        ui.apply_size(first.clone(), 1024);
        ui.apply_size(second.clone(), 0);
        assert_eq!(ui.apps[1].size_kib, None);
        ui.apply_size(second.clone(), 2048);
        assert_eq!(format_size(ui.apps[1].size_kib), "2.0 MiB");
        assert_eq!(format_size(ui.apps[0].size_kib), "777 KiB");
        assert_eq!(format_size(None), "—");
        assert!(ui.folder_sizes.contains(&second));
        assert!(!ui.folder_sizes.contains(&first));
    }

    #[test]
    fn size_keeps_unknown_distinct_from_zero() {
        assert_eq!(format_size(None), "—");
        assert_eq!(format_size(Some(0)), "0 KiB");
        assert_eq!(format_size(Some(1024)), "1.0 MiB");
        assert!(size_tooltip(Some(1024), false, true).contains("Steam"));
        assert!(!size_tooltip(Some(1024), false, false).contains("Steam"));
        assert_eq!(format_size(Some(1024)), "1.0 MiB");
        assert_eq!(show_date("20261220"), "2026/12/20");
        assert_eq!(show_date(""), tr!("未知", "Unknown"));
        assert_eq!(
            short_install_date("2026/12/20（注册表估算）"),
            tr!("约 2026/12/20", "~ 2026/12/20")
        );
        assert_eq!(short_install_date("2026/12/20（安装/更新）"), "2026/12/20");
    }
    #[cfg(not(windows))]
    #[test]
    fn synthetic_inventory_renders_at_minimum_and_default_sizes() {
        let ctx = egui::Context::default();
        apply_style(&ctx);
        let mut ui = LastTrace::new(&ctx);
        ui.rx = None;
        let report = detailed_inventory().unwrap();
        ui.apps = report.apps;
        ui.meta = report.meta;
        ui.selected = Some(ui.apps[0].id.clone());
        assert!(Filter::Running.matches(&ui.apps[0], ui.meta.get(&ui.apps[0].id)));
        assert!(Filter::Admin.matches(&ui.apps[6], ui.meta.get(&ui.apps[6].id)));
        assert_eq!(
            ui.meta.get(&ui.apps[5].id).unwrap().last_used.as_deref(),
            None
        );
        assert!(matches_search(&ui.apps[0], " shore audio "));
        assert!(!matches_search(&ui.apps[0], "unrelated program"));
        ui.apps.iter().for_each(|app| {
            ui.checked.insert(app.id.clone());
        });
        ui.sort = Sort::Size;
        let (queue, excluded) = ui.batch_selection();
        assert!(
            queue
                .windows(2)
                .all(|pair| pair[0].size_kib >= pair[1].size_kib)
        );
        assert!(excluded.iter().any(|(name, _)| name == "Audio Workbench"));
        for chinese in [false, true] {
            i18n::set_test_language(chinese);
            assert_eq!(Filter::All.label(), if chinese { "全部" } else { "All" });
            for (w, h) in [(1060.0, 590.0), (1450.0, 850.0)] {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h))),
                    ..Default::default()
                };
                let output = ctx.run(input, |ctx| ui.render(ctx));
                assert!(!output.shapes.iter().any(|entry| {
                    if let egui::Shape::Text(shape) = &entry.shape {
                        matches!(
                            shape.galley.job.text.as_str(),
                            "导出" | "Export" | "最近活动" | "Last activity"
                        )
                    } else {
                        false
                    }
                }));
                assert!(output.shapes.iter().any(|entry| {
                    if let egui::Shape::Text(shape) = &entry.shape {
                        shape.galley.job.text
                            == if chinese {
                                "应用卸载"
                            } else {
                                "App uninstaller"
                            }
                    } else {
                        false
                    }
                }));
            }
        }
    }
}
