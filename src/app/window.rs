//! Main application window: sidebar navigation + content pages.

use glib::{clone, ControlFlow, SourceId};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{self as gtk, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::time::Duration;

use crate::models::{ServiceAction, UnitId, UnitKind, UnitSummary};
use crate::services::{
    JournalService, SettingsService, SystemInfoService, UnitFiles, UnitListing, UnitService,
};
use crate::ui::{
    AboutPage, DashboardPage, DependencyGraph, InspectorPage, ServicesView, SettingsPage, Sidebar,
    SidebarPage, UnitFilePage,
};
use crate::utils::confirmation_text;
use crate::RUNTIME;

const FOLLOW_INTERVAL_MS: u64 = 2_000;

glib::wrapper! {
    pub struct SystemdHubWindow(ObjectSubclass<imp::SystemdHubWindow>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
                    gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl SystemdHubWindow {
    pub fn new(app: &adw::Application) -> Self {
        glib::Object::builder()
            .property("application", app)
            .property("title", "Systemd Hub")
            .property("default-width", 1280)
            .property("default-height", 800)
            .build()
    }
}

mod imp {
    use super::*;
    use adw::subclass::prelude::*;

    #[derive(Default)]
    pub struct SystemdHubWindow {
        pub toast_overlay: RefCell<Option<adw::ToastOverlay>>,
        pub content_stack: RefCell<Option<gtk::Stack>>,
        pub dashboard: RefCell<Option<DashboardPage>>,
        pub sidebar: RefCell<Option<Sidebar>>,
        pub services_view: RefCell<Option<ServicesView>>,
        pub settings_page: RefCell<Option<SettingsPage>>,
        pub about_page: RefCell<Option<AboutPage>>,
        pub unit_service: RefCell<Option<UnitService>>,
        pub selected_unit: RefCell<Option<UnitId>>,
        pub dependency_graph: RefCell<Option<DependencyGraph>>,
        /// Unit kind shown on the shared units page.
        pub unit_kind: Cell<UnitKind>,
        /// Listing in flight; aborted when a newer one starts.
        pub list_task: RefCell<Option<tokio::task::AbortHandle>>,
        /// Scroll to the open unit once the pending listing arrives.
        pub reveal_selected: Cell<bool>,
        /// An "unsaved changes" question is on screen.
        pub asking_unsaved: Cell<bool>,
        /// Last partial-listing warning shown, so refreshes do not repeat it.
        pub list_warning: RefCell<Option<String>>,
        pub follow_source: RefCell<Option<SourceId>>,
        pub built: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SystemdHubWindow {
        const NAME: &'static str = "SystemdHubWindow";
        type Type = super::SystemdHubWindow;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for SystemdHubWindow {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.build_ui();
            obj.setup_actions();
            obj.setup_close_guard();
            obj.load_dashboard();
            obj.refresh_units();
        }

        fn dispose(&self) {
            if let Some(id) = self.follow_source.borrow_mut().take() {
                id.remove();
            }
        }
    }

    impl WidgetImpl for SystemdHubWindow {}
    impl WindowImpl for SystemdHubWindow {}
    impl ApplicationWindowImpl for SystemdHubWindow {}
    impl AdwApplicationWindowImpl for SystemdHubWindow {}
}

impl SystemdHubWindow {
    fn build_ui(&self) {
        let imp = self.imp();
        if imp.built.replace(true) {
            return;
        }

        *imp.unit_service.borrow_mut() = Some(UnitService::new());

        let sidebar = Sidebar::new();
        let dashboard = DashboardPage::new();
        let services_view = ServicesView::new();
        let settings_page = SettingsPage::new();
        settings_page.set_theme(SettingsService::load_theme());
        let about_page = AboutPage::new();

        let content_stack = gtk::Stack::new();
        content_stack.set_hexpand(true);
        content_stack.set_vexpand(true);
        content_stack.add_named(&dashboard.widget, Some("dashboard"));
        content_stack.add_named(&services_view.widget, Some("units"));
        content_stack.add_named(&settings_page.widget, Some("settings"));
        content_stack.add_named(&about_page.widget, Some("about"));
        content_stack.set_visible_child_name("dashboard");

        let sidebar_page = adw::NavigationPage::builder()
            .title("Systemd Hub")
            .child(&sidebar.widget)
            .build();
        let content_page = adw::NavigationPage::builder()
            .title("Content")
            .child(&content_stack)
            .build();

        let split = adw::NavigationSplitView::new();
        split.set_sidebar(Some(&sidebar_page));
        split.set_content(Some(&content_page));
        split.set_min_sidebar_width(200.0);
        split.set_max_sidebar_width(280.0);
        split.set_sidebar_width_fraction(0.18);

        let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&split));

        self.set_content(Some(&toast_overlay));

        *imp.toast_overlay.borrow_mut() = Some(toast_overlay);
        *imp.content_stack.borrow_mut() = Some(content_stack);
        *imp.dashboard.borrow_mut() = Some(dashboard);
        *imp.services_view.borrow_mut() = Some(services_view);
        *imp.settings_page.borrow_mut() = Some(settings_page);
        *imp.about_page.borrow_mut() = Some(about_page);

        sidebar.connect_page_selected(clone!(
            #[weak(rename_to = window)]
            self,
            move |page| {
                if window.keep_unsaved_page(page) {
                    return;
                }
                {
                    let stack = window.imp().content_stack.borrow();
                    let Some(stack) = stack.as_ref() else {
                        return;
                    };
                    match page {
                        SidebarPage::Dashboard => stack.set_visible_child_name("dashboard"),
                        SidebarPage::Units(_) => stack.set_visible_child_name("units"),
                        SidebarPage::Settings => stack.set_visible_child_name("settings"),
                        SidebarPage::About => stack.set_visible_child_name("about"),
                    }
                }
                match page {
                    SidebarPage::Dashboard => window.load_dashboard(),
                    SidebarPage::Units(kind) => window.show_unit_kind(kind),
                    _ => {}
                }
            }
        ));
        *imp.sidebar.borrow_mut() = Some(sidebar);

        if let Some(page) = imp.settings_page.borrow().as_ref() {
            page.connect_theme_changed(clone!(
                #[weak(rename_to = window)]
                self,
                move |theme| {
                    if let Err(e) = SettingsService::set_theme(theme) {
                        tracing::error!(error = %e, "failed to save theme preference");
                        window.toast(&format!("Failed to save theme: {e}"));
                    }
                }
            ));
        }

        if let Some(view) = imp.services_view.borrow().as_ref() {
            // Selection = row highlight only. Does not open the detail panel.
            view.connect_selection_changed(clone!(
                #[weak(rename_to = window)]
                self,
                move |unit| {
                    window.on_unit_selected(unit);
                }
            ));

            // Click / Enter activates the row → open detail for that service.
            view.connect_unit_activated(clone!(
                #[weak(rename_to = window)]
                self,
                move |unit| {
                    window.on_unit_activated(unit);
                }
            ));

            view.connect_follow_toggled(clone!(
                #[weak(rename_to = window)]
                self,
                move |enabled| {
                    window.set_follow_mode(enabled);
                }
            ));

            view.connect_inspector_page_changed(clone!(
                #[weak(rename_to = window)]
                self,
                move |page| {
                    window.on_inspector_page_changed(page);
                }
            ));

            view.detail().connect_enable_toggled(clone!(
                #[weak(rename_to = window)]
                self,
                move |enabled| {
                    let action = if enabled {
                        ServiceAction::Enable
                    } else {
                        ServiceAction::Disable
                    };
                    window.perform_service_action(action);
                }
            ));

            view.detail().connect_open_unit(clone!(
                #[weak(rename_to = window)]
                self,
                move |name| {
                    window.open_related_unit(name);
                }
            ));

            view.file().connect_save(clone!(
                #[weak(rename_to = window)]
                self,
                move |files, text| window.save_unit_file(files, text)
            ));
            view.file().connect_remove_override(clone!(
                #[weak(rename_to = window)]
                self,
                move |files| window.remove_override(files)
            ));
            view.file().connect_cancel(clone!(
                #[weak(rename_to = window)]
                self,
                move || window.guard_unsaved(|window| {
                    if let Some(page) = window.file_page() {
                        page.stop_editing();
                    }
                    window.refresh_files();
                })
            ));

            // Closing the inspector (button or hide gesture) drops highlight.
            view.widget.connect_notify_local(
                Some("show-sidebar"),
                clone!(
                    #[weak(rename_to = window)]
                    self,
                    move |split, _| {
                        if !split.shows_sidebar() {
                            // Gesture/button hid the panel — clear open unit + highlight.
                            let still_open = window.imp().selected_unit.borrow().is_some();
                            if still_open && window.has_unsaved_edits() {
                                // Bring the panel back while asking.
                                let split = split.clone();
                                glib::idle_add_local_once(move || {
                                    split.set_show_sidebar(true);
                                    window.guard_unsaved(Self::close_unit_detail);
                                });
                            } else if still_open {
                                window.close_unit_detail();
                            }
                        }
                    }
                ),
            );
        }
    }

    fn setup_actions(&self) {
        let refresh_services = gio::SimpleAction::new("refresh-services", None);
        refresh_services.connect_activate(clone!(
            #[weak(rename_to = window)]
            self,
            move |_, _| {
                window.refresh_units();
            }
        ));
        self.add_action(&refresh_services);

        let refresh_logs = gio::SimpleAction::new("refresh-logs", None);
        refresh_logs.connect_activate(clone!(
            #[weak(rename_to = window)]
            self,
            move |_, _| {
                window.refresh_logs();
            }
        ));
        self.add_action(&refresh_logs);

        let service_action =
            gio::SimpleAction::new("service-action", Some(glib::VariantTy::STRING));
        service_action.connect_activate(clone!(
            #[weak(rename_to = window)]
            self,
            move |_, param| {
                let Some(variant) = param else { return };
                let Some(action_str) = variant.str() else {
                    return;
                };
                let action = match action_str {
                    "start" => ServiceAction::Start,
                    "stop" => ServiceAction::Stop,
                    "restart" => ServiceAction::Restart,
                    "reload" => ServiceAction::Reload,
                    "enable" => ServiceAction::Enable,
                    "disable" => ServiceAction::Disable,
                    _ => return,
                };
                window.perform_service_action(action);
            }
        ));
        self.add_action(&service_action);

        let show_dependencies = gio::SimpleAction::new("show-dependencies", None);
        show_dependencies.connect_activate(clone!(
            #[weak(rename_to = window)]
            self,
            move |_, _| window.show_dependencies()
        ));
        self.add_action(&show_dependencies);

        if let Some(app) = self.application() {
            app.set_accels_for_action("win.refresh-services", &["<Control>r"]);
            app.set_accels_for_action("win.refresh-logs", &["<Control><Shift>r"]);
        }
    }

    fn toast(&self, message: &str) {
        let toast = adw::Toast::new(message);
        toast.set_use_markup(false);
        toast.set_timeout(3);
        if let Some(overlay) = self.imp().toast_overlay.borrow().as_ref() {
            overlay.add_toast(toast);
        }
    }

    fn load_dashboard(&self) {
        let imp = self.imp();
        if let Some(page) = imp.dashboard.borrow().as_ref() {
            page.set_loading();
        }

        let result = SystemInfoService::collect();
        if let Some(page) = imp.dashboard.borrow().as_ref() {
            match result {
                Ok(info) => page.set_info(&info),
                Err(e) => {
                    tracing::error!(error = %e, "failed to load system info");
                    page.set_error(&e.to_string());
                }
            }
        }
    }

    fn refresh_units(&self) {
        let imp = self.imp();
        let kind = imp.unit_kind.get();
        if let Some(view) = imp.services_view.borrow().as_ref() {
            view.set_status(&format!("Loading {}…", kind.plural()));
        }

        let Some(service) = imp.unit_service.borrow().clone() else {
            return;
        };

        let (tx, rx) = async_channel::bounded(1);
        let task = RUNTIME.spawn(async move {
            let result = service.list_units(kind).await;
            let _ = tx.send(result).await;
        });
        if let Some(previous) = imp.list_task.replace(Some(task.abort_handle())) {
            previous.abort();
        }

        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let received = rx.recv().await;
                // The user moved to another kind meanwhile; its own refresh follows.
                if window.imp().unit_kind.get() != kind {
                    return;
                }
                match received {
                    Ok(Ok(UnitListing { units, warning })) => {
                        let count = units.len();
                        let imp = window.imp();
                        let previous = imp.list_warning.replace(warning.clone());
                        if let Some(warning) = warning.filter(|w| previous.as_ref() != Some(w)) {
                            tracing::warn!(%warning, "partial unit listing");
                            window.toast(&warning);
                        }
                        // Keep highlight on the unit that still has detail open.
                        let preserve = {
                            let open = imp.selected_unit.borrow().clone();
                            let visible = imp
                                .services_view
                                .borrow()
                                .as_ref()
                                .map(|v| v.is_inspector_visible())
                                .unwrap_or(false);
                            if visible {
                                open
                            } else {
                                None
                            }
                        };
                        if let Some(view) = imp.services_view.borrow().as_ref() {
                            view.set_units(units, preserve.as_ref());
                            if imp.reveal_selected.take() {
                                if let Some(id) = preserve.as_ref() {
                                    view.list().scroll_to_unit(id);
                                }
                            }
                        }
                        tracing::info!(count, kind = kind.plural(), "loaded units");
                    }
                    Ok(Err(e)) => {
                        tracing::error!(error = %e, "failed to list units");
                        if let Some(view) = window.imp().services_view.borrow().as_ref() {
                            view.set_status(&format!("Error: {e}"));
                        }
                        window.toast(&format!("Failed to list {}: {e}", kind.plural()));
                    }
                    Err(_) => tracing::debug!("unit listing superseded by a newer one"),
                }
            }
        ));
    }

    /// List selection changed (highlight / unselect).
    ///
    /// Does **not** open the inspector. While detail is open, the open unit stays
    /// highlighted — other highlight changes are snapped back unless the panel
    /// is closed.
    fn on_unit_selected(&self, unit: Option<UnitSummary>) {
        let imp = self.imp();
        let open_unit = imp.selected_unit.borrow().clone();
        let inspector_open = imp
            .services_view
            .borrow()
            .as_ref()
            .map(|v| v.is_inspector_visible())
            .unwrap_or(false);

        match unit {
            None => {
                if inspector_open {
                    // Selection was cleared (e.g. filter) while detail is open:
                    // restore highlight on the open unit when possible.
                    if let Some(id) = open_unit {
                        if let Some(view) = imp.services_view.borrow().as_ref() {
                            if view.select_unit(&id) {
                                return;
                            }
                        }
                    }
                    if self.has_unsaved_edits() {
                        return;
                    }
                    self.close_unit_detail();
                } else {
                    *imp.selected_unit.borrow_mut() = None;
                }
            }
            Some(summary) => {
                if inspector_open {
                    if let Some(open) = open_unit.as_ref() {
                        if summary.id() != *open {
                            // Keep highlight locked to the unit shown in detail.
                            // Switching detail only happens via click activate.
                            if let Some(view) = imp.services_view.borrow().as_ref() {
                                let _ = view.select_unit(open);
                            }
                            return;
                        }
                    }
                    return;
                }
                // Panel closed: track highlight only until activate opens detail.
                *imp.selected_unit.borrow_mut() = Some(summary.id());
            }
        }
    }

    /// Show `kind` on the shared units page, closing the current detail panel.
    fn show_unit_kind(&self, kind: UnitKind) {
        let imp = self.imp();
        if imp.unit_kind.get() == kind {
            return;
        }
        self.close_unit_detail();
        imp.unit_kind.set(kind);
        imp.reveal_selected.set(false);
        if let Some(view) = imp.services_view.borrow().as_ref() {
            view.list().set_kind(kind);
        }
        self.refresh_units();
    }

    /// Jump to the unit activated by the open timer, socket or path.
    ///
    /// Units only ever activate units of their own manager, so the scope carries over.
    fn open_related_unit(&self, name: String) {
        let selected = self.imp().selected_unit.borrow().clone();
        if let Some(UnitId { scope, .. }) = selected {
            let id = UnitId { scope, name };
            self.guard_unsaved(move |window| window.jump_to_unit(id));
        }
    }

    /// Show a unit the user did not pick from the list, on the page of its kind.
    fn jump_to_unit(&self, id: UnitId) {
        let imp = self.imp();
        let Some(kind) = UnitKind::from_name(&id.name) else {
            return;
        };
        // Selecting the page only reloads the list when the kind changes.
        let same_kind = imp.unit_kind.get() == kind;
        if let Some(sidebar) = imp.sidebar.borrow().as_ref() {
            sidebar.select_page(SidebarPage::Units(kind));
        }
        if let Some(view) = imp.services_view.borrow().as_ref() {
            view.list().show_all_categories();
            view.set_status(&format!("Loading {}…", kind.plural()));
        }
        imp.reveal_selected.set(true);
        self.open_unit(id);
        if same_kind {
            self.refresh_units();
        }
    }

    /// Open the dependency graph around the selected unit.
    fn show_dependencies(&self) {
        let imp = self.imp();
        let Some(id) = imp.selected_unit.borrow().clone() else {
            self.toast("No unit selected");
            return;
        };
        let graph = imp
            .dependency_graph
            .borrow_mut()
            .get_or_insert_with(|| self.build_dependency_graph())
            .clone();
        graph.present(id, self);
    }

    fn build_dependency_graph(&self) -> DependencyGraph {
        let graph = DependencyGraph::new();
        graph.connect_load(clone!(
            #[weak(rename_to = window)]
            self,
            move |id| window.load_dependencies(id)
        ));
        graph.connect_open(clone!(
            #[weak(rename_to = window)]
            self,
            move |id| window.guard_unsaved(move |window| window.jump_to_unit(id))
        ));
        graph
    }

    fn load_dependencies(&self, id: UnitId) {
        let Some(service) = self.imp().unit_service.borrow().clone() else {
            return;
        };
        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let id_for_task = id.clone();
                let result = RUNTIME
                    .spawn(async move { service.dependencies(&id_for_task).await })
                    .await
                    .unwrap_or_else(|e| Err(e.into()));
                let Some(graph) = window.imp().dependency_graph.borrow().clone() else {
                    return;
                };
                match result {
                    Ok(map) => graph.set_map(map),
                    Err(e) => {
                        tracing::error!(error = %format!("{e:#}"), unit = %id, "failed to load dependencies");
                        graph.set_error(&id, &format!("{e:#}"));
                    }
                }
            }
        ));
    }

    /// Explicit row activate (single-click / Enter): open inspector + load detail.
    fn on_unit_activated(&self, unit: UnitSummary) {
        let id = unit.id();
        let already_open = self.imp().selected_unit.borrow().as_ref() == Some(&id);
        if already_open && self.has_unsaved_edits() {
            return;
        }
        self.guard_unsaved(move |window| window.open_unit(id));
    }

    fn open_unit(&self, id: UnitId) {
        let imp = self.imp();
        *imp.selected_unit.borrow_mut() = Some(id.clone());

        if let Some(view) = imp.services_view.borrow().as_ref() {
            view.open_details(&id);
            view.detail().set_loading(&id);
            view.file().clear();
            view.logs().clear();
        }
        self.set_follow_mode(false);
        self.load_unit_detail(id);
    }

    /// Close detail panel and clear list highlight.
    fn close_unit_detail(&self) {
        let imp = self.imp();
        if imp.selected_unit.borrow().is_none()
            && !imp
                .services_view
                .borrow()
                .as_ref()
                .map(|v| v.is_inspector_visible())
                .unwrap_or(false)
        {
            return;
        }
        *imp.selected_unit.borrow_mut() = None;
        self.set_follow_mode(false);
        if let Some(view) = imp.services_view.borrow().as_ref() {
            view.clear_selection_ui();
        }
    }

    fn on_inspector_page_changed(&self, page: InspectorPage) {
        match page {
            InspectorPage::Details | InspectorPage::File => {
                // Stop auto-follow when leaving logs.
                if let Some(view) = self.imp().services_view.borrow().as_ref() {
                    view.logs().set_follow_enabled(false);
                }
                self.set_follow_mode(false);
                if page == InspectorPage::File {
                    self.refresh_files();
                }
            }
            InspectorPage::Logs => {
                self.refresh_logs();
            }
        }
    }

    fn setup_close_guard(&self) {
        self.connect_close_request(|window| {
            if !window.has_unsaved_edits() {
                return glib::Propagation::Proceed;
            }
            window.guard_unsaved(|window| window.close());
            glib::Propagation::Stop
        });
    }

    fn file_page(&self) -> Option<UnitFilePage> {
        let view = self.imp().services_view.borrow();
        view.as_ref().map(|view| view.file().clone())
    }

    fn has_unsaved_edits(&self) -> bool {
        self.file_page().is_some_and(|page| page.is_dirty())
    }

    /// Run `then` right away, or after the user agrees to lose unsaved edits.
    fn guard_unsaved(&self, then: impl FnOnce(&Self) + 'static) {
        if !self.has_unsaved_edits() {
            then(self);
            return;
        }
        if self.imp().asking_unsaved.replace(true) {
            return;
        }
        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let discard = window
                    .confirm(
                        "Discard unsaved changes?",
                        "Your edits to this unit file have not been saved.",
                        "Keep Editing",
                        "Discard",
                    )
                    .await;
                window.imp().asking_unsaved.set(false);
                if discard {
                    if let Some(page) = window.file_page() {
                        page.stop_editing();
                    }
                    then(&window);
                }
            }
        ));
    }

    /// Switching to another unit kind closes the editor. With unsaved edits, go
    /// back to the current kind, ask, and return true to stop the switch.
    fn keep_unsaved_page(&self, page: SidebarPage) -> bool {
        let current = self.imp().unit_kind.get();
        let SidebarPage::Units(kind) = page else {
            return false;
        };
        if kind == current || !self.has_unsaved_edits() {
            return false;
        }
        // Not from inside the selection signal that is still being handled.
        glib::idle_add_local_once(clone!(
            #[weak(rename_to = window)]
            self,
            move || {
                window.select_page(SidebarPage::Units(current));
                window.guard_unsaved(move |window| window.select_page(page));
            }
        ));
        true
    }

    fn select_page(&self, page: SidebarPage) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.select_page(page);
        }
    }

    /// Load the open unit's files into the File tab, unless they are being edited.
    fn refresh_files(&self) {
        let imp = self.imp();
        let (Some(id), Some(page), Some(service)) = (
            imp.selected_unit.borrow().clone(),
            self.file_page(),
            imp.unit_service.borrow().clone(),
        ) else {
            return;
        };
        if page.is_editing() {
            return;
        }
        page.set_loading();
        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let id_for_task = id.clone();
                let result = RUNTIME
                    .spawn(async move { service.load_files(&id_for_task).await })
                    .await;
                if window.imp().selected_unit.borrow().as_ref() != Some(&id) || page.is_editing() {
                    return;
                }
                match result {
                    Ok(Ok(files)) => page.set_files(files),
                    Ok(Err(e)) => {
                        tracing::error!(error = %format!("{e:#}"), unit = %id, "failed to load unit files");
                        page.set_error(&format!("{e:#}"));
                    }
                    Err(e) => page.set_error(&e.to_string()),
                }
            }
        ));
    }

    /// Check the edited text, ask about any problems, then write it.
    fn save_unit_file(&self, files: UnitFiles, text: String) {
        let (Some(page), Some(service)) =
            (self.file_page(), self.imp().unit_service.borrow().clone())
        else {
            return;
        };
        let Ok(target) = files.target.clone() else {
            return;
        };
        page.set_busy(true);
        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let (id, active) = (files.id.clone(), files.active);
                let checker = service.clone();
                let text_to_check = text.clone();
                let problems = RUNTIME
                    .spawn(async move { checker.check_file(&files, &text_to_check).await })
                    .await
                    .unwrap_or_else(|e| vec![e.to_string()]);
                if !problems.is_empty() {
                    let save_anyway = window
                        .confirm(
                            "Save with problems?",
                            &problems.join("\n"),
                            "Keep Editing",
                            "Save Anyway",
                        )
                        .await;
                    if !save_anyway {
                        page.set_busy(false);
                        return;
                    }
                }
                let id_for_task = id.clone();
                let result = RUNTIME
                    .spawn(async move { service.save_file(&id_for_task, &target, &text).await })
                    .await
                    .unwrap_or_else(|e| Err(e.into()));
                window.finish_file_change(id, active, "Saved", result);
            }
        ));
    }

    fn remove_override(&self, files: UnitFiles) {
        let (Some(page), Some(service)) =
            (self.file_page(), self.imp().unit_service.borrow().clone())
        else {
            return;
        };
        let Ok(target) = files.target.clone() else {
            return;
        };
        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let body = format!(
                    "This deletes {} and returns {} to its original settings.",
                    target.path.display(),
                    files.id
                );
                if !window
                    .confirm("Remove override?", &body, "Cancel", "Remove")
                    .await
                {
                    return;
                }
                page.set_busy(true);
                let (id, active) = (files.id.clone(), files.active);
                let id_for_task = id.clone();
                let result = RUNTIME
                    .spawn(async move { service.remove_override(&id_for_task, &target).await })
                    .await
                    .unwrap_or_else(|e| Err(e.into()));
                window.finish_file_change(id, active, "Removed the override", result);
            }
        ));
    }

    /// Report a finished write and reload what is on screen. On failure the
    /// editor keeps its text.
    fn finish_file_change(
        &self,
        id: UnitId,
        active: bool,
        done: &str,
        result: anyhow::Result<Option<String>>,
    ) {
        let still_open = self.imp().selected_unit.borrow().as_ref() == Some(&id);
        let page = self.file_page().filter(|_| still_open);
        match result {
            Ok(warning) => {
                if let Some(page) = page {
                    page.stop_editing();
                    self.refresh_files();
                    self.load_unit_detail(id.clone());
                }
                if let Some(warning) = warning {
                    tracing::error!(unit = %id, %warning, "reload after write failed");
                    self.toast(&format!("{done}, but {warning}"));
                } else if active {
                    self.toast_restart(&format!("{done}. Restart {id} to apply"), id);
                } else {
                    self.toast(&format!("{done}: {id}"));
                }
            }
            Err(e) => {
                tracing::error!(error = %format!("{e:#}"), unit = %id, "unit file change failed");
                if let Some(page) = page {
                    page.set_busy(false);
                }
                self.toast(&format!("Not changed: {e:#}"));
            }
        }
    }

    /// Toast that offers a restart but never restarts by itself.
    fn toast_restart(&self, message: &str, id: UnitId) {
        let toast = adw::Toast::new(message);
        toast.set_use_markup(false);
        toast.set_timeout(10);
        toast.set_button_label(Some("Restart"));
        toast.connect_button_clicked(clone!(
            #[weak(rename_to = window)]
            self,
            move |_| window.request_action(id.clone(), ServiceAction::Restart)
        ));
        if let Some(overlay) = self.imp().toast_overlay.borrow().as_ref() {
            overlay.add_toast(toast);
        }
    }

    fn load_unit_detail(&self, id: UnitId) {
        let imp = self.imp();
        let Some(service) = imp.unit_service.borrow().clone() else {
            return;
        };

        let (tx, rx) = async_channel::bounded(1);
        let id_for_task = id.clone();
        RUNTIME.spawn(async move {
            let result = service.get_detail(&id_for_task).await;
            let _ = tx.send(result).await;
        });

        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                match rx.recv().await {
                    Ok(Ok(detail)) => {
                        let current = window.imp().selected_unit.borrow().clone();
                        if current != Some(detail.id()) {
                            return;
                        }
                        if let Some(view) = window.imp().services_view.borrow().as_ref() {
                            view.detail().set_detail(&detail);
                        }
                    }
                    Ok(Err(e)) => {
                        tracing::error!(error = %e, unit = %id, "failed to load unit detail");
                        window.toast(&format!("Failed to load {id}: {e}"));
                    }
                    Err(_) => {}
                }
            }
        ));
    }

    /// Run `action` on the open unit, asking first when it could end the session
    /// or takes other running units down with it.
    fn perform_service_action(&self, action: ServiceAction) {
        let Some(id) = self.imp().selected_unit.borrow().clone() else {
            self.toast("No unit selected");
            return;
        };
        self.request_action(id, action);
    }

    fn request_action(&self, id: UnitId, action: ServiceAction) {
        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                let affected = window.affected_by(&id, action).await;
                if let Some(body) = confirmation_text(&id.name, action, &affected) {
                    let heading = format!("{} {id}?", action.label());
                    if !window
                        .confirm(&heading, &body, "Cancel", action.label())
                        .await
                    {
                        // The Enabled switch already moved; put it back.
                        window.load_unit_detail(id);
                        return;
                    }
                }
                window.run_action(id, action);
            }
        ));
    }

    /// Running units that stop or restart along with `id`.
    async fn affected_by(&self, id: &UnitId, action: ServiceAction) -> Vec<String> {
        if !matches!(action, ServiceAction::Stop | ServiceAction::Restart) {
            return Vec::new();
        }
        let Some(service) = self.imp().unit_service.borrow().clone() else {
            return Vec::new();
        };
        let id_for_task = id.clone();
        RUNTIME
            .spawn(async move { service.stop_impact(&id_for_task).await })
            .await
            .unwrap_or_else(|e| Err(e.into()))
            .unwrap_or_else(|e| {
                // Unknown impact must not make the unit impossible to stop.
                tracing::warn!(error = %format!("{e:#}"), unit = %id, "failed to find affected units");
                Vec::new()
            })
    }

    /// Ask before something destructive. `cancel` is the default and Esc answer.
    async fn confirm(&self, heading: &str, body: &str, cancel: &str, confirm: &str) -> bool {
        let dialog = adw::AlertDialog::new(Some(heading), Some(body));
        dialog.add_response("cancel", cancel);
        dialog.add_response("confirm", confirm);
        dialog.set_response_appearance("confirm", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        dialog.choose_future(self).await == "confirm"
    }

    fn run_action(&self, id: UnitId, action: ServiceAction) {
        let imp = self.imp();
        let Some(service) = imp.unit_service.borrow().clone() else {
            return;
        };

        self.toast(&format!("{} {}…", action.label(), id));

        let (tx, rx) = async_channel::bounded(1);
        let id_for_task = id.clone();
        RUNTIME.spawn(async move {
            let result = service.perform_action(&id_for_task, action).await;
            let _ = tx.send(result).await;
        });

        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                match rx.recv().await {
                    Ok(Ok(())) => {
                        window.toast(&format!("{} succeeded for {}", action.label(), id));
                        glib::timeout_add_local_once(
                            Duration::from_millis(400),
                            clone!(
                                #[weak]
                                window,
                                move || {
                                    window.load_unit_detail(id.clone());
                                    window.refresh_units();
                                    let logs_open = window
                                        .imp()
                                        .services_view
                                        .borrow()
                                        .as_ref()
                                        .map(|v| v.is_logs_visible())
                                        .unwrap_or(false);
                                    if logs_open {
                                        window.refresh_logs();
                                    }
                                }
                            ),
                        );
                    }
                    Ok(Err(e)) => {
                        // {:#} includes the full anyhow cause chain (e.g. Polkit errors).
                        tracing::error!(
                            error = %format!("{e:#}"),
                            unit = %id,
                            action = action.as_str(),
                            "action failed"
                        );
                        window.toast(&format!("{} failed: {e:#}", action.label()));
                        // Resync detail UI (e.g. Enabled switch) after a failed action.
                        window.load_unit_detail(id.clone());
                    }
                    Err(_) => {}
                }
            }
        ));
    }

    fn refresh_logs(&self) {
        let imp = self.imp();
        let Some(id) = imp.selected_unit.borrow().clone() else {
            if let Some(view) = imp.services_view.borrow().as_ref() {
                view.logs().clear();
            }
            return;
        };

        // Only fetch when the Logs tab is actually visible.
        let logs_visible = imp
            .services_view
            .borrow()
            .as_ref()
            .map(|v| v.is_logs_visible())
            .unwrap_or(false);
        if !logs_visible {
            return;
        }

        if let Some(view) = imp.services_view.borrow().as_ref() {
            view.logs().set_status("Loading logs…");
        }

        let (tx, rx) = async_channel::bounded(1);
        let id_for_task = id.clone();
        RUNTIME.spawn(async move {
            let result = JournalService::fetch_logs(&id_for_task, 200).await;
            let _ = tx.send(result).await;
        });

        glib::spawn_future_local(clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                match rx.recv().await {
                    Ok(Ok(entries)) => {
                        let current = window.imp().selected_unit.borrow().clone();
                        if current.as_ref() != Some(&id) {
                            return;
                        }
                        if let Some(view) = window.imp().services_view.borrow().as_ref() {
                            if !view.is_logs_visible() {
                                return;
                            }
                            view.logs().set_entries(entries);
                        }
                    }
                    Ok(Err(e)) => {
                        tracing::error!(error = %e, unit = %id, "failed to load logs");
                        if let Some(view) = window.imp().services_view.borrow().as_ref() {
                            view.logs().set_status(&format!("Error: {e}"));
                        }
                    }
                    Err(_) => {}
                }
            }
        ));
    }

    fn set_follow_mode(&self, enabled: bool) {
        let imp = self.imp();
        if let Some(id) = imp.follow_source.borrow_mut().take() {
            id.remove();
        }
        if !enabled {
            return;
        }

        let id = glib::timeout_add_local(
            Duration::from_millis(FOLLOW_INTERVAL_MS),
            clone!(
                #[weak(rename_to = window)]
                self,
                #[upgrade_or]
                ControlFlow::Break,
                move || {
                    let still = window
                        .imp()
                        .services_view
                        .borrow()
                        .as_ref()
                        .map(|v| v.is_logs_visible() && v.logs().is_follow_enabled())
                        .unwrap_or(false);
                    if still {
                        window.refresh_logs();
                        ControlFlow::Continue
                    } else {
                        ControlFlow::Break
                    }
                }
            ),
        );
        *imp.follow_source.borrow_mut() = Some(id);
    }
}
