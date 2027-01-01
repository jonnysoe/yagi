use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, unbounded};
use gpui::prelude::FluentBuilder;
use gpui::{
    App, AppContext, Bounds, Context, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, WindowBounds, WindowOptions, deferred, div,
    point, px, rgb, size,
};

use crate::archives::{TargetConfig, resolve_qt_packages};
use crate::cache::{CachedModules, MetadataCache};
use crate::cli::format_version_banner;
use crate::http::{DEFAULT_BASE_URL, HttpClient};
use crate::installer::{InstallProgress, ProgressCallback, run_installer};
use crate::log::Logger;
use crate::metadata::{ArchiveId, MetadataClient, get_arch_dir_name};
use crate::updater::update_qt_installation;
use crate::version::QtVersion;
use crate::win::{default_qt_install_dir, nproc};

const DEFAULT_ENABLED_MODULES: &[&str] = &["core", "qt5compat", "qtshadertools", "qtcharts"];

#[derive(Debug, Clone)]
enum GuiEvent {
    VersionsLoaded(Result<Vec<QtVersion>, String>),
    ModulesLoaded {
        version: QtVersion,
        arch: String,
        modules: Result<Vec<String>, String>,
    },
    LogLine(String),
    Progress(InstallProgress),
    InstallFinished(Result<(), String>),
}

#[derive(Debug, Clone)]
struct ModuleItem {
    name: String,
    checked: bool,
}

pub struct YagiGui {
    tx: Sender<GuiEvent>,
    rx: Receiver<GuiEvent>,
    install_dir: PathBuf,
    versions: Vec<QtVersion>,
    selected_version: Option<QtVersion>,
    selected_arch: Option<String>,
    dropdown_open: bool,
    loading_versions: bool,
    loading_modules: bool,
    modules: Vec<ModuleItem>,
    logs: Vec<String>,
    log_scroll: ScrollHandle,
    dragging_scrollbar: bool,
    installing: bool,
    has_patching: bool,
    progress_completed: usize,
    progress_total: usize,
    progress_phase: String,
}

impl YagiGui {
    fn new(cx: &mut Context<Self>) -> Self {
        let (tx, rx) = unbounded();
        let install_dir = default_qt_install_dir();
        let cache = MetadataCache::load(&install_dir);
        let cached_versions = cache.parsed_versions();
        let has_cached = !cached_versions.is_empty();
        let mut logs = vec![format!("INFO    : {}", format_version_banner())];
        if has_cached {
            logs.push(format!(
                "INFO    : Loaded {} cached Qt versions from {}",
                cached_versions.len(),
                MetadataCache::cache_path(&install_dir).display()
            ));
        }

        let mut gui = Self {
            tx,
            rx,
            install_dir,
            versions: cached_versions.clone(),
            selected_version: None,
            selected_arch: None,
            dropdown_open: false,
            loading_versions: !has_cached,
            loading_modules: false,
            modules: default_module_items(&[]),
            logs,
            log_scroll: ScrollHandle::new(),
            dragging_scrollbar: false,
            installing: false,
            has_patching: true,
            progress_completed: 0,
            progress_total: 0,
            progress_phase: "Ready".to_string(),
        };

        if let Some(latest) = cached_versions.first().cloned() {
            gui.select_version(latest);
        }

        gui.spawn_event_pump(cx);
        gui.fetch_versions_bg();
        gui
    }

    fn spawn_event_pump(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(40))
                    .await;
                let res = this.update(cx, |view, cx| {
                    let mut changed = false;
                    while let Ok(ev) = view.rx.try_recv() {
                        changed = true;
                        view.handle_event(ev);
                    }
                    if changed {
                        cx.notify();
                    }
                });
                if res.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn handle_event(&mut self, ev: GuiEvent) {
        match ev {
            GuiEvent::VersionsLoaded(Ok(vers)) => {
                self.loading_versions = false;
                let latest = vers.first().cloned();
                self.versions = vers;
                if let Some(v) = latest {
                    self.select_version(v);
                }
            }
            GuiEvent::VersionsLoaded(Err(e)) => {
                self.loading_versions = false;
                self.logs.push(format!("ERROR   : Failed to load versions: {e}"));
            }
            GuiEvent::ModulesLoaded {
                version,
                arch,
                modules,
            } => {
                if self.selected_version.as_ref() == Some(&version) {
                    self.loading_modules = false;
                    self.selected_arch = Some(arch.clone());
                    match modules {
                        Ok(list) => {
                            self.modules = default_module_items(&list);
                            self.logs.push(format!(
                                "INFO    : Loaded {} modules for Qt {} ({})",
                                list.len(),
                                version,
                                arch
                            ));
                        }
                        Err(e) => {
                            self.modules = default_module_items(&[]);
                            self.logs
                                .push(format!("WARNING : Could not load modules for {version}: {e}"));
                        }
                    }
                }
            }
            GuiEvent::LogLine(line) => {
                let max_y = f32::from(self.log_scroll.max_offset().y);
                let cur_y = -f32::from(self.log_scroll.offset().y);
                let was_at_bottom = max_y <= 1.0 || (max_y - cur_y) <= 24.0;
                self.logs.push(line);
                if was_at_bottom {
                    self.log_scroll.scroll_to_item(self.logs.len().saturating_sub(1));
                }
            }
            GuiEvent::Progress(prog) => match prog {
                InstallProgress::Downloading {
                    completed,
                    total,
                    package,
                } => {
                    let patch_step = usize::from(self.has_patching);
                    self.progress_total = total * 2 + patch_step;
                    self.progress_completed = completed;
                    self.progress_phase = if package.is_empty() {
                        format!("Downloading: {completed} / {total} packages")
                    } else {
                        format!("Downloading: {completed} / {total} ({package})")
                    };
                }
                InstallProgress::Extracting {
                    completed,
                    total,
                    package,
                } => {
                    let patch_step = usize::from(self.has_patching);
                    self.progress_total = total * 2 + patch_step;
                    self.progress_completed = total + completed;
                    self.progress_phase =
                        format!("Extracting: {completed} / {total} ({package})");
                }
                InstallProgress::Patching => {
                    self.progress_phase = "Patching Qt installation...".to_string();
                }
                InstallProgress::Finished { elapsed_secs } => {
                    if self.progress_total == 0 {
                        self.progress_total = 1;
                    }
                    self.progress_completed = self.progress_total;
                    self.progress_phase = format!("Completed in {elapsed_secs:.2}s");
                }
            },
            GuiEvent::InstallFinished(res) => {
                self.installing = false;
                match res {
                    Ok(()) => {
                        self.logs.push("INFO    : Finished installation".to_string());
                    }
                    Err(e) => {
                        self.progress_phase = "Failed".to_string();
                        self.logs.push(format!("ERROR   : {e}"));
                    }
                }
            }
        }
    }

    fn fetch_versions_bg(&self) {
        let tx = self.tx.clone();
        let install_dir = self.install_dir.clone();
        std::thread::spawn(move || {
            let logger = Logger::stderr_only();
            let res = (|| -> crate::error::Result<Option<Vec<QtVersion>>> {
                let http = HttpClient::new(30.0)?;
                let archive_id = ArchiveId::new("qt", "windows", "desktop")?;
                let meta = MetadataClient {
                    http: &http,
                    base_url: DEFAULT_BASE_URL,
                    logger: &logger,
                };
                let groups = meta.fetch_versions(&archive_id, None)?;
                let mut fetched_desc: Vec<QtVersion> = groups.into_iter().flatten().collect();
                fetched_desc.sort();
                fetched_desc.reverse();

                let mut cache = MetadataCache::load(&install_dir);
                let updated = cache.merge_newer_versions(&fetched_desc);
                if updated.is_some() {
                    if let Err(e) = cache.save(&install_dir) {
                        let _ = tx.send(GuiEvent::LogLine(format!(
                            "WARNING : Failed to write version cache: {e}"
                        )));
                    }
                }
                Ok(updated)
            })();
            match res {
                Ok(Some(versions)) => {
                    let _ = tx.send(GuiEvent::VersionsLoaded(Ok(versions)));
                }
                Ok(None) => {
                    let _ = tx.send(GuiEvent::LogLine(
                        "INFO    : Version cache is up to date.".to_string(),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(GuiEvent::VersionsLoaded(Err(e.to_string())));
                }
            }
        });
    }

    fn select_version(&mut self, version: QtVersion) {
        self.selected_version = Some(version.clone());
        self.selected_arch = None;
        self.dropdown_open = false;

        let cache = MetadataCache::load(&self.install_dir);
        if let Some(cached) = cache.modules_by_version.get(&version.to_string()) {
            self.loading_modules = false;
            self.selected_arch = Some(cached.arch.clone());
            self.modules = default_module_items(&cached.modules);
            self.logs.push(format!(
                "INFO    : Loaded {} cached modules for Qt {} ({})",
                cached.modules.len(),
                version,
                cached.arch
            ));
            return;
        }

        self.loading_modules = true;
        let tx = self.tx.clone();
        let install_dir = self.install_dir.clone();
        std::thread::spawn(move || {
            let logger = Logger::stderr_only();
            let res = (|| -> crate::error::Result<(String, Vec<String>)> {
                let http = HttpClient::new(30.0)?;
                let archive_id = ArchiveId::new("qt", "windows", "desktop")?;
                let meta = MetadataClient {
                    http: &http,
                    base_url: DEFAULT_BASE_URL,
                    logger: &logger,
                };
                let arch = meta.resolve_windows_arch(&archive_id, &version, None, false)?;
                let mods = meta.fetch_modules(&archive_id, &version, &arch)?;
                let names: Vec<String> = mods
                    .iter()
                    .map(|m| MetadataClient::extract_module_short_name(&m.name, &arch))
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();

                let mut cache = MetadataCache::load(&install_dir);
                cache.modules_by_version.insert(
                    version.to_string(),
                    CachedModules {
                        arch: arch.clone(),
                        modules: names.clone(),
                    },
                );
                let _ = cache.save(&install_dir);

                Ok((arch, names))
            })();
            match res {
                Ok((arch, mods)) => {
                    let _ = tx.send(GuiEvent::ModulesLoaded {
                        version,
                        arch,
                        modules: Ok(mods),
                    });
                }
                Err(e) => {
                    let _ = tx.send(GuiEvent::ModulesLoaded {
                        version,
                        arch: String::new(),
                        modules: Err(e.to_string()),
                    });
                }
            }
        });
    }

    fn scroll_log_to_pointer_y(&self, pointer_y: f32) {
        let bounds = self.log_scroll.bounds();
        let top = f32::from(bounds.top());
        let height = f32::from(bounds.size.height);
        let max_y = f32::from(self.log_scroll.max_offset().y).max(0.0);
        if height <= 0.0 || max_y <= 0.0 {
            return;
        }
        let ratio = ((pointer_y - top) / height).clamp(0.0, 1.0);
        let target_y = ratio * max_y;
        self.log_scroll.set_offset(point(px(0.0), px(-target_y)));
    }

    fn start_install(&mut self) {
        if self.installing {
            return;
        }
        let Some(version) = self.selected_version.clone() else {
            return;
        };

        let include_base = self
            .modules
            .iter()
            .find(|m| m.name == "core")
            .is_some_and(|m| m.checked);
        let selected_modules: Vec<String> = self
            .modules
            .iter()
            .filter(|m| m.checked && m.name != "core")
            .map(|m| m.name.clone())
            .collect();

        if !include_base && selected_modules.is_empty() {
            self.logs
                .push("ERROR   : Select at least 'core' or one module to install.".to_string());
            return;
        }

        self.installing = true;
        self.has_patching = include_base;
        self.progress_completed = 0;
        self.progress_total = 0;
        self.progress_phase = "Resolving packages...".to_string();

        let tx = self.tx.clone();
        let base_dir = self.install_dir.clone();
        let explicit_arch = self.selected_arch.clone();

        std::thread::spawn(move || {
            let log_tx = tx.clone();
            let logger = Logger::with_callback(Arc::new(move |line| {
                let _ = log_tx.send(GuiEvent::LogLine(line.to_string()));
            }));

            let prog_tx = tx.clone();
            let progress: ProgressCallback = Arc::new(move |p| {
                let _ = prog_tx.send(GuiEvent::Progress(p));
            });

            let res = (|| -> crate::error::Result<()> {
                let start = std::time::Instant::now();
                logger.info(format!(
                    "Starting installation of Qt {} to {} ({} download workers)",
                    version,
                    base_dir.display(),
                    nproc()
                ));
                let http = HttpClient::new(30.0)?;
                let archive_id = ArchiveId::new("qt", "windows", "desktop")?;
                let meta = MetadataClient {
                    http: &http,
                    base_url: DEFAULT_BASE_URL,
                    logger: &logger,
                };
                let arch = meta.resolve_windows_arch(
                    &archive_id,
                    &version,
                    explicit_arch.as_deref(),
                    false,
                )?;
                let packages = resolve_qt_packages(
                    &http,
                    &logger,
                    DEFAULT_BASE_URL,
                    &archive_id,
                    &version,
                    &arch,
                    &selected_modules,
                    None,
                    include_base,
                )?;
                let temp_dir = tempfile::tempdir().map_err(|e| crate::error::YagiError::Io {
                    path: std::env::temp_dir(),
                    source: e,
                })?;
                let qt_prefix = base_dir
                    .join(version.dir_name())
                    .join(get_arch_dir_name("windows", &arch));
                run_installer(
                    &packages,
                    &base_dir,
                    Some(&qt_prefix),
                    temp_dir.path(),
                    false,
                    false,
                    &http,
                    &logger,
                    Some(progress),
                )?;
                if include_base {
                    let _ = tx.send(GuiEvent::Progress(InstallProgress::Patching));
                    let cfg = TargetConfig {
                        version,
                        target: "desktop".to_string(),
                        arch,
                        os_name: "windows".to_string(),
                    };
                    update_qt_installation(&cfg, &base_dir, &logger)?;
                }
                let _ = tx.send(GuiEvent::Progress(InstallProgress::Finished {
                    elapsed_secs: start.elapsed().as_secs_f64(),
                }));
                Ok(())
            })();

            let _ = tx.send(GuiEvent::InstallFinished(res.map_err(|e| e.to_string())));
        });
    }
}

fn default_module_items(available: &[String]) -> Vec<ModuleItem> {
    let mut seen = BTreeSet::new();
    let mut items = Vec::new();

    // `core` is always first and default enabled.
    seen.insert("core".to_string());
    items.push(ModuleItem {
        name: "core".to_string(),
        checked: true,
    });

    // Ensure the requested default-enabled modules are present even before metadata arrives.
    for def in DEFAULT_ENABLED_MODULES {
        if *def == "core" {
            continue;
        }
        if available.is_empty() || available.iter().any(|m| m == def) {
            if seen.insert((*def).to_string()) {
                items.push(ModuleItem {
                    name: (*def).to_string(),
                    checked: true,
                });
            }
        }
    }

    for m in available {
        if seen.insert(m.clone()) {
            let checked = DEFAULT_ENABLED_MODULES.contains(&m.as_str());
            items.push(ModuleItem {
                name: m.clone(),
                checked,
            });
        }
    }
    items
}

impl Render for YagiGui {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected_label: SharedString = match &self.selected_version {
            Some(v) => format!("Qt {v}").into(),
            None if self.loading_versions => "Loading versions...".into(),
            None => "Select Qt version".into(),
        };

        let ratio = if self.progress_total > 0 {
            (self.progress_completed as f32 / self.progress_total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bar_pct = (ratio * 100.0).round();

        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(0x181a1f))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.dragging_scrollbar {
                        this.dragging_scrollbar = false;
                        cx.notify();
                    }
                }),
            )
            .text_color(rgb(0xe5e7eb))
            .p(px(16.0))
            .gap(px(12.0))
            // Header
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(gpui::FontWeight::BOLD)
                            .child("yagi — Yet Another GUI Installer"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(0x9ca3af))
                            .child(format!("Install dir: {}", self.install_dir.display())),
                    ),
            )
            // Top controls: Version dropdown + Install button
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("version-dropdown-btn")
                            .flex()
                            .items_center()
                            .justify_between()
                            .w(px(240.0))
                            .px(px(12.0))
                            .py(px(8.0))
                            .bg(rgb(0x232730))
                            .border_1()
                            .border_color(rgb(0x3b4252))
                            .rounded(px(6.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.installing && !this.versions.is_empty() {
                                    this.dropdown_open = !this.dropdown_open;
                                    cx.notify();
                                }
                            }))
                            .child(selected_label)
                            .child(div().text_color(rgb(0x9ca3af)).child("▼")),
                    )
                    .child(
                        div()
                            .id("install-btn")
                            .px(px(18.0))
                            .py(px(8.0))
                            .rounded(px(6.0))
                            .bg(if self.installing || self.selected_version.is_none() {
                                rgb(0x374151)
                            } else {
                                rgb(0x2563eb)
                            })
                            .text_color(rgb(0xffffff))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_install();
                                cx.notify();
                            }))
                            .child(if self.installing {
                                "Installing..."
                            } else {
                                "Install"
                            }),
                    ),
            )
            // Modules checkboxes
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .p(px(10.0))
                    .bg(rgb(0x1f232a))
                    .border_1()
                    .border_color(rgb(0x2e3440))
                    .rounded(px(6.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(0xd1d5db))
                            .child(if self.loading_modules {
                                "Modules (loading...)"
                            } else {
                                "Modules"
                            }),
                    )
                    .child(
                        div()
                            .id("modules-grid")
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .max_h(px(130.0))
                            .overflow_y_scroll()
                            .children(self.modules.iter().enumerate().map(|(idx, item)| {
                                let mark = if item.checked { "☑" } else { "☐" };
                                let label: SharedString = format!("{mark} {}", item.name).into();
                                div()
                                    .id(SharedString::from(format!("mod-{}", item.name)))
                                    .px(px(8.0))
                                    .py(px(4.0))
                                    .rounded(px(4.0))
                                    .bg(if item.checked {
                                        rgb(0x1e3a8a)
                                    } else {
                                        rgb(0x2b303b)
                                    })
                                    .text_size(px(12.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !this.installing {
                                            if let Some(m) = this.modules.get_mut(idx) {
                                                m.checked = !m.checked;
                                            }
                                            cx.notify();
                                        }
                                    }))
                                    .child(label)
                            })),
                    ),
            )
            // Middle: Verbose CLI log output panel with vertical scrollbar
            .child({
                let viewport_h = f32::from(self.log_scroll.bounds().size.height).max(1.0);
                let max_y = f32::from(self.log_scroll.max_offset().y).max(0.0);
                let scrolled_y = (-f32::from(self.log_scroll.offset().y)).clamp(0.0, max_y);
                let has_overflow = max_y > 0.5;
                let (thumb_top_ratio, thumb_h_ratio) = if has_overflow {
                    let content_h = viewport_h + max_y;
                    let h_ratio = (viewport_h / content_h).clamp(0.08, 1.0);
                    let top_ratio = (scrolled_y / max_y) * (1.0 - h_ratio);
                    (top_ratio, h_ratio)
                } else {
                    (0.0, 1.0)
                };

                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h(px(160.0))
                    .bg(rgb(0x111317))
                    .border_1()
                    .border_color(rgb(0x2e3440))
                    .rounded(px(6.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .id("verbose-log-panel")
                            .track_scroll(&self.log_scroll)
                            .flex()
                            .flex_col()
                            .flex_1()
                            .h_full()
                            .p(px(10.0))
                            .overflow_y_scroll()
                            .gap(px(2.0))
                            .children(self.logs.iter().enumerate().map(|(i, line)| {
                                div()
                                    .id(i)
                                    .text_size(px(12.0))
                                    .text_color(if line.starts_with("ERROR") {
                                        rgb(0xf87171)
                                    } else if line.starts_with("WARNING") {
                                        rgb(0xfbbf24)
                                    } else {
                                        rgb(0xd1d5db)
                                    })
                                    .child(SharedString::from(line.clone()))
                            })),
                    )
                    .child(
                        div()
                            .id("verbose-log-scrollbar")
                            .relative()
                            .w(px(12.0))
                            .h_full()
                            .bg(rgb(0x161920))
                            .border_l_1()
                            .border_color(rgb(0x232730))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                    this.dragging_scrollbar = true;
                                    this.scroll_log_to_pointer_y(f32::from(event.position.y));
                                    cx.notify();
                                }),
                            )
                            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                                if this.dragging_scrollbar {
                                    this.scroll_log_to_pointer_y(f32::from(event.position.y));
                                    cx.notify();
                                }
                            }))
                            .on_mouse_up(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dragging_scrollbar = false;
                                    cx.notify();
                                }),
                            )
                            .when(has_overflow, |track| {
                                track.child(
                                    div()
                                        .absolute()
                                        .left(px(2.0))
                                        .right(px(2.0))
                                        .top(gpui::relative(thumb_top_ratio))
                                        .h(gpui::relative(thumb_h_ratio))
                                        .rounded(px(4.0))
                                        .bg(if self.dragging_scrollbar {
                                            rgb(0x60a5fa)
                                        } else {
                                            rgb(0x4b5563)
                                        }),
                                )
                            }),
                    )
            })
            // Bottom: Progress bar
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .justify_between()
                            .text_size(px(12.0))
                            .text_color(rgb(0xd1d5db))
                            .child(SharedString::from(self.progress_phase.clone()))
                            .child(SharedString::from(format!(
                                "{}/{} ({:.0}%)",
                                self.progress_completed, self.progress_total, bar_pct
                            ))),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(12.0))
                            .bg(rgb(0x2b303b))
                            .rounded(px(6.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(ratio))
                                    .bg(rgb(0x2563eb)),
                            ),
                    ),
            )
            .when(self.dropdown_open, |el| {
                el.child(
                    deferred(
                        div()
                            .id("version-dropdown-list")
                            .absolute()
                            .top(px(88.0))
                            .left(px(16.0))
                            .w(px(240.0))
                            .max_h(px(260.0))
                            .overflow_y_scroll()
                            .bg(rgb(0x232730))
                            .border_1()
                            .border_color(rgb(0x4b5563))
                            .rounded(px(6.0))
                            .children(self.versions.iter().cloned().map(|ver| {
                                let label: SharedString = format!("Qt {ver}").into();
                                div()
                                    .id(SharedString::from(format!("ver-{ver}")))
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .hover(|s| s.bg(rgb(0x374151)))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.select_version(ver.clone());
                                        cx.notify();
                                    }))
                                    .child(label)
                            })),
                    )
                    .with_priority(1),
                )
            })
    }
}

pub fn launch_gui() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(860.0), px(640.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            },
            |_window, cx| cx.new(YagiGui::new),
        )
        .detach();
        cx.activate(true);
    });
}
