//! Unit list (services, timers, sockets, paths) with search, category chips, sort, and ColumnView.

use gtk4::prelude::*;
use gtk4::{
    self as gtk, gio, Align, CheckButton, ColumnView, ColumnViewColumn, CustomFilter, CustomSorter,
    FilterChange, FilterListModel, Image, Label, MultiSorter, Orientation, PolicyType,
    ScrolledWindow, SearchEntry, SignalListItemFactory, SingleSelection, SortListModel,
    ToggleButton,
};
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::models::{StateTone, UnitCategory, UnitId, UnitKind, UnitProps, UnitSummary};
use crate::ui::UnitObject;
use crate::utils::format_timestamp;

/// Active category chip: one category or All.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CategoryFilter {
    All,
    Only(UnitCategory),
}

impl CategoryFilter {
    /// Services default to Applications, what users care about most. Other kinds
    /// are few and mostly System, so they start unfiltered.
    fn default_for(kind: UnitKind) -> Self {
        match kind {
            UnitKind::Service => Self::Only(UnitCategory::Application),
            _ => Self::All,
        }
    }
}

const ORIGIN_CSS: &str = ".origin-badge { \
    padding: 1px 8px; \
    border-radius: 99px; \
    background: alpha(currentColor, 0.1); \
}";

/// Kinds that activate other units.
const ACTIVATORS: &[UnitKind] = &[UnitKind::Timer, UnitKind::Socket, UnitKind::Path];

fn next_run(unit: &UnitSummary) -> Option<u64> {
    match unit.props {
        Some(UnitProps::Timer { next, .. }) => next,
        _ => None,
    }
}

fn last_run(unit: &UnitSummary) -> Option<u64> {
    match unit.props {
        Some(UnitProps::Timer { last, .. }) => last,
        _ => None,
    }
}

/// Listen addresses or watched paths.
fn activation_source(unit: &UnitSummary) -> String {
    match &unit.props {
        Some(UnitProps::Socket { listen: items, .. } | UnitProps::Path { watches: items })
            if !items.is_empty() =>
        {
            items.join(", ")
        }
        _ => "—".into(),
    }
}

fn activates(unit: &UnitSummary) -> String {
    if unit.triggers.is_empty() {
        "—".into()
    } else {
        unit.triggers.join(", ")
    }
}

/// Earliest first, with missing times last.
fn compare_times(a: Option<u64>, b: Option<u64>) -> std::cmp::Ordering {
    a.unwrap_or(u64::MAX).cmp(&b.unwrap_or(u64::MAX))
}

/// Adwaita semantic CSS classes used for state labels/icons.
const TONE_CLASSES: &[&str] = &["success", "warning", "error", "dimmed"];

fn tone_css_class(tone: StateTone) -> Option<&'static str> {
    match tone {
        StateTone::Success => Some("success"),
        StateTone::Warning => Some("warning"),
        StateTone::Error => Some("error"),
        StateTone::Muted => Some("dimmed"),
        StateTone::Normal => None,
    }
}

fn apply_tone(widget: &impl WidgetExt, tone: StateTone) {
    for class in TONE_CLASSES {
        widget.remove_css_class(class);
    }
    if let Some(class) = tone_css_class(tone) {
        widget.add_css_class(class);
    }
}

/// Symbolic icon for a systemd ActiveState value.
fn active_state_icon(active_state: &str) -> &'static str {
    match active_state {
        "active" => "emblem-ok-symbolic",
        // Red "X" — tone forced to Error in active_icon_column.
        "inactive" => "window-close-symbolic",
        "failed" => "dialog-error-symbolic",
        "activating" | "deactivating" | "reloading" => "content-loading-symbolic",
        _ => "dialog-question-symbolic",
    }
}

/// Icon color for ActiveState; inactive uses red X, not the muted tone.
fn active_state_icon_tone(summary: &UnitSummary) -> StateTone {
    if summary.active_state == "inactive" {
        StateTone::Error
    } else {
        summary.active_state_tone()
    }
}

pub struct ServiceListPage {
    pub widget: adw::ToolbarView,
    store: gio::ListStore,
    selection: SingleSelection,
    column_view: ColumnView,
    filter: CustomFilter,
    status_label: Label,
    total_count: Rc<Cell<u32>>,
    category_filter: Rc<Cell<CategoryFilter>>,
    kind: Rc<Cell<UnitKind>>,
    /// Last chip used for each kind, restored when switching back.
    category_by_kind: RefCell<HashMap<UnitKind, CategoryFilter>>,
    chips: Vec<(CategoryFilter, ToggleButton)>,
    /// Columns that only apply to some kinds.
    kind_columns: Vec<(ColumnViewColumn, &'static [UnitKind])>,
    title: Label,
    search_entry: SearchEntry,
    search_text: Rc<RefCell<String>>,
    /// When true, selection signals are ignored (list rebuild / programmatic select).
    suppress_selection: Rc<Cell<bool>>,
}

impl ServiceListPage {
    pub fn new() -> Self {
        let store = gio::ListStore::new::<UnitObject>();

        let search_text = Rc::new(RefCell::new(String::new()));
        let search_text_filter = search_text.clone();
        let kind = Rc::new(Cell::new(UnitKind::Service));
        let category_filter = Rc::new(Cell::new(CategoryFilter::default_for(kind.get())));
        let category_filter_for_match = category_filter.clone();

        let filter = CustomFilter::new(move |obj| {
            let Some(unit) = obj.downcast_ref::<UnitObject>() else {
                return false;
            };

            let cat_ok = match category_filter_for_match.get() {
                CategoryFilter::All => true,
                CategoryFilter::Only(cat) => unit.category() == cat,
            };
            if !cat_ok {
                return false;
            }

            let q = search_text_filter.borrow().to_lowercase();
            if q.is_empty() {
                return true;
            }
            unit.name().to_lowercase().contains(&q)
                || unit.description().to_lowercase().contains(&q)
                || unit.active_state().to_lowercase().contains(&q)
                || unit.sub_state().to_lowercase().contains(&q)
                || unit.enabled_state().to_lowercase().contains(&q)
                || unit.category().label().to_lowercase().contains(&q)
                || unit
                    .summary()
                    .triggers
                    .join(" ")
                    .to_lowercase()
                    .contains(&q)
        });

        let filter_model = FilterListModel::new(Some(store.clone()), Some(filter.clone()));

        let name_sorter = CustomSorter::new(|a, b| {
            let a = a
                .downcast_ref::<UnitObject>()
                .map(|u| u.name())
                .unwrap_or_default();
            let b = b
                .downcast_ref::<UnitObject>()
                .map(|u| u.name())
                .unwrap_or_default();
            a.to_lowercase().cmp(&b.to_lowercase()).into()
        });

        let multi = MultiSorter::new();
        let sort_model = SortListModel::new(Some(filter_model), Some(multi.clone()));
        let selection = SingleSelection::new(Some(sort_model));
        selection.set_autoselect(false);
        selection.set_can_unselect(true);

        let column_view = ColumnView::builder()
            .model(&selection)
            .reorderable(false)
            .show_row_separators(true)
            .show_column_separators(false)
            // Click activates the row (opens detail). Hover only prelights — it does
            // not select or open the inspector (see window on_unit_activated).
            .single_click_activate(true)
            .enable_rubberband(false)
            .hexpand(true)
            .vexpand(true)
            .build();

        // Clicked column header first, then name.
        if let Some(sorter) = column_view.sorter() {
            multi.append(sorter);
        }
        multi.append(name_sorter);

        column_view.append_column(&Self::text_column(
            "Name",
            220,
            true,
            |u| u.name(),
            |_| StateTone::Normal,
            |a, b| a.name().to_lowercase().cmp(&b.name().to_lowercase()).into(),
        ));
        column_view.append_column(&Self::text_column(
            "Description",
            260,
            true,
            |u| u.description(),
            |_| StateTone::Normal,
            |a, b| {
                a.description()
                    .to_lowercase()
                    .cmp(&b.description().to_lowercase())
                    .into()
            },
        ));
        column_view.append_column(&Self::origin_column());

        let kind_columns: Vec<(ColumnViewColumn, &'static [UnitKind])> = vec![
            (
                Self::text_column(
                    "Next",
                    160,
                    false,
                    |u| format_timestamp(next_run(&u.summary())),
                    |_| StateTone::Normal,
                    |a, b| compare_times(next_run(&a.summary()), next_run(&b.summary())).into(),
                ),
                &[UnitKind::Timer],
            ),
            (
                Self::text_column(
                    "Last",
                    160,
                    false,
                    |u| format_timestamp(last_run(&u.summary())),
                    |_| StateTone::Normal,
                    |a, b| compare_times(last_run(&a.summary()), last_run(&b.summary())).into(),
                ),
                &[UnitKind::Timer],
            ),
            (
                Self::text_column(
                    "Listen",
                    240,
                    true,
                    |u| activation_source(&u.summary()),
                    |_| StateTone::Normal,
                    |a, b| {
                        activation_source(&a.summary())
                            .cmp(&activation_source(&b.summary()))
                            .into()
                    },
                ),
                &[UnitKind::Socket],
            ),
            (
                Self::text_column(
                    "Watches",
                    240,
                    true,
                    |u| activation_source(&u.summary()),
                    |_| StateTone::Normal,
                    |a, b| {
                        activation_source(&a.summary())
                            .cmp(&activation_source(&b.summary()))
                            .into()
                    },
                ),
                &[UnitKind::Path],
            ),
            (
                Self::text_column(
                    "Activates",
                    200,
                    true,
                    |u| activates(&u.summary()),
                    |_| StateTone::Normal,
                    |a, b| activates(&a.summary()).cmp(&activates(&b.summary())).into(),
                ),
                ACTIVATORS,
            ),
            (Self::running_checkbox_column(), &[UnitKind::Service]),
        ];
        let (running_column, _) = kind_columns.last().expect("running column");
        for (column, kinds) in &kind_columns {
            column.set_visible(kinds.contains(&kind.get()));
            if column != running_column {
                column_view.append_column(column);
            }
        }

        column_view.append_column(&Self::active_icon_column());
        column_view.append_column(&Self::text_column(
            "Status",
            110,
            false,
            |u| u.sub_state(),
            |u| u.summary().sub_state_tone(),
            |a, b| a.sub_state().cmp(&b.sub_state()).into(),
        ));
        column_view.append_column(&Self::text_column(
            "Enabled",
            100,
            false,
            |u| u.enabled_state(),
            |u| u.summary().enabled_state_tone(),
            |a, b| a.enabled_state().cmp(&b.enabled_state()).into(),
        ));
        column_view.append_column(running_column);

        let scrolled = ScrolledWindow::builder()
            .child(&column_view)
            .hexpand(true)
            .vexpand(true)
            .build();

        let search_entry = SearchEntry::builder()
            .placeholder_text(format!("Search {}…", kind.get().plural()))
            .hexpand(true)
            .build();

        let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some("Refresh"));
        refresh_btn.set_action_name(Some("win.refresh-services"));

        let status_label = Label::builder()
            .label("Not loaded yet")
            .css_classes(["dimmed"])
            .xalign(0.0)
            .hexpand(true)
            .build();

        let total_count = Rc::new(Cell::new(0u32));

        let search_bar = gtk::Box::new(Orientation::Horizontal, 8);
        search_bar.set_margin_start(8);
        search_bar.set_margin_end(8);
        search_bar.set_margin_top(6);
        search_bar.set_margin_bottom(6);
        search_bar.append(&search_entry);
        search_bar.append(&refresh_btn);

        let chip_box = gtk::Box::new(Orientation::Horizontal, 6);
        chip_box.set_margin_start(8);
        chip_box.set_margin_end(8);
        chip_box.set_margin_top(0);
        chip_box.set_margin_bottom(8);
        chip_box.add_css_class("linked");

        let chips: &[(CategoryFilter, &str, &str)] = &[
            (
                CategoryFilter::Only(UnitCategory::Application),
                "Applications",
                "Packaged applications (nginx, docker, …)",
            ),
            (
                CategoryFilter::Only(UnitCategory::System),
                "System",
                "Core OS and infrastructure units",
            ),
            (
                CategoryFilter::Only(UnitCategory::Custom),
                "Custom",
                "Units under /etc or /usr/local",
            ),
            (
                CategoryFilter::Only(UnitCategory::User),
                "User",
                "User-session units (systemctl --user)",
            ),
            (
                CategoryFilter::Only(UnitCategory::Generated),
                "Generated",
                "Generator and transient units",
            ),
            (CategoryFilter::All, "All", "Everything"),
        ];

        let mut chip_buttons: Vec<(CategoryFilter, ToggleButton)> = Vec::new();
        for (value, label, tooltip) in chips {
            let btn = ToggleButton::with_label(label);
            btn.set_tooltip_text(Some(tooltip));
            btn.set_group(chip_buttons.first().map(|(_, anchor)| anchor));
            if *value == category_filter.get() {
                btn.set_active(true);
            }

            let cat_state = category_filter.clone();
            let filter_for_chip = filter.clone();
            let status = status_label.clone();
            let selection_for_status = selection.clone();
            let total_for_status = total_count.clone();
            let kind_for_chip = kind.clone();
            let chip_value = *value;
            btn.connect_toggled(move |btn| {
                if !btn.is_active() {
                    return;
                }
                cat_state.set(chip_value);
                filter_for_chip.changed(FilterChange::Different);
                Self::write_status_label(
                    &status,
                    selection_for_status.n_items(),
                    total_for_status.get(),
                    chip_value,
                    kind_for_chip.get(),
                );
            });
            chip_box.append(&btn);
            chip_buttons.push((*value, btn));
        }

        let chips_scroll = ScrolledWindow::builder()
            .child(&chip_box)
            .hexpand(true)
            .hscrollbar_policy(PolicyType::Automatic)
            .vscrollbar_policy(PolicyType::Never)
            .build();
        chips_scroll.set_propagate_natural_height(true);

        let header = adw::HeaderBar::new();
        let title = Label::builder()
            .label(kind.get().title())
            .css_classes(["title"])
            .build();
        header.set_title_widget(Some(&title));

        let bottom = gtk::Box::new(Orientation::Horizontal, 8);
        bottom.set_margin_start(12);
        bottom.set_margin_end(12);
        bottom.set_margin_top(4);
        bottom.set_margin_bottom(4);
        bottom.append(&status_label);

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.add_top_bar(&search_bar);
        toolbar.add_top_bar(&chips_scroll);
        toolbar.set_content(Some(&scrolled));
        toolbar.add_bottom_bar(&bottom);

        let filter_for_search = filter.clone();
        let search_text_for_entry = search_text.clone();
        let status_for_search = status_label.clone();
        let selection_for_search = selection.clone();
        let total_for_search = total_count.clone();
        let cat_for_search = category_filter.clone();
        let kind_for_search = kind.clone();
        search_entry.connect_search_changed(move |entry| {
            let text = entry.text().to_string();
            if *search_text_for_entry.borrow() == text {
                return;
            }
            *search_text_for_entry.borrow_mut() = text;
            filter_for_search.changed(FilterChange::Different);
            Self::write_status_label(
                &status_for_search,
                selection_for_search.n_items(),
                total_for_search.get(),
                cat_for_search.get(),
                kind_for_search.get(),
            );
        });

        Self {
            widget: toolbar,
            store,
            selection,
            column_view,
            filter,
            status_label,
            total_count,
            category_filter,
            kind,
            category_by_kind: RefCell::new(HashMap::new()),
            chips: chip_buttons,
            kind_columns,
            title,
            search_entry,
            search_text,
            suppress_selection: Rc::new(Cell::new(false)),
        }
    }

    fn write_status_label(
        label: &Label,
        visible: u32,
        total: u32,
        category: CategoryFilter,
        kind: UnitKind,
    ) {
        if total == 0 {
            label.set_label(&format!("No {} found", kind.plural()));
            return;
        }
        let noun = match category {
            CategoryFilter::All => {
                if visible == 1 {
                    kind.suffix()
                } else {
                    kind.plural()
                }
            }
            CategoryFilter::Only(c) => {
                if visible == 1 {
                    c.singular()
                } else {
                    // Prefer plural chip labels where natural.
                    match c {
                        UnitCategory::Application => "applications",
                        UnitCategory::System => "system",
                        UnitCategory::Custom => "custom",
                        UnitCategory::User => "user",
                        UnitCategory::Generated => "generated",
                    }
                }
            }
        };
        if matches!(category, CategoryFilter::All) || visible == total {
            label.set_label(&format!("{visible} {noun}"));
        } else {
            label.set_label(&format!("{visible} {noun} · {total} total"));
        }
    }

    fn refresh_status(&self) {
        Self::write_status_label(
            &self.status_label,
            self.selection.n_items(),
            self.total_count.get(),
            self.category_filter.get(),
            self.kind.get(),
        );
    }

    /// Switch to another unit kind: clears the rows and search, and swaps the
    /// title, columns and category chip. The caller loads the new rows.
    pub fn set_kind(&self, kind: UnitKind) {
        let previous = self.kind.replace(kind);
        self.category_by_kind
            .borrow_mut()
            .insert(previous, self.category_filter.get());

        self.suppress_selection.set(true);
        self.store.remove_all();
        self.suppress_selection.set(false);
        self.total_count.set(0);

        self.title.set_label(kind.title());
        self.search_text.borrow_mut().clear();
        self.search_entry.set_text("");
        self.search_entry
            .set_placeholder_text(Some(&format!("Search {}…", kind.plural())));
        for (column, kinds) in &self.kind_columns {
            column.set_visible(kinds.contains(&kind));
        }

        let category = self
            .category_by_kind
            .borrow()
            .get(&kind)
            .copied()
            .unwrap_or(CategoryFilter::default_for(kind));
        self.activate_chip(category);
        self.filter.changed(FilterChange::Different);
    }

    /// Select the All chip, so that any unit of the current kind is visible.
    pub fn show_all_categories(&self) {
        self.activate_chip(CategoryFilter::All);
    }

    fn activate_chip(&self, category: CategoryFilter) {
        if let Some((_, chip)) = self.chips.iter().find(|(value, _)| *value == category) {
            chip.set_active(true);
        }
    }

    fn text_column(
        title: &str,
        width: i32,
        expand: bool,
        get: impl Fn(&UnitObject) -> String + 'static,
        tone: impl Fn(&UnitObject) -> StateTone + 'static,
        sort: impl Fn(&UnitObject, &UnitObject) -> gtk::Ordering + 'static,
    ) -> ColumnViewColumn {
        let factory = SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let label = Label::builder()
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            item.downcast_ref::<gtk::ListItem>()
                .expect("ListItem")
                .set_child(Some(&label));
        });

        let get = Rc::new(get);
        let tone = Rc::new(tone);
        let get_bind = get.clone();
        let tone_bind = tone.clone();
        factory.connect_bind(move |_, item| {
            let list_item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let Some(obj) = list_item.item() else { return };
            let Some(unit) = obj.downcast_ref::<UnitObject>() else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            if let Ok(label) = child.downcast::<Label>() {
                label.set_label(&get_bind(unit));
                apply_tone(&label, tone_bind(unit));
            }
        });

        let sorter = CustomSorter::new(move |a, b| {
            let a = a.downcast_ref::<UnitObject>();
            let b = b.downcast_ref::<UnitObject>();
            match (a, b) {
                (Some(a), Some(b)) => sort(a, b),
                _ => gtk::Ordering::Equal,
            }
        });

        ColumnViewColumn::builder()
            .title(title)
            .factory(&factory)
            .expand(expand)
            .fixed_width(width)
            .sorter(&sorter)
            .resizable(true)
            .build()
    }

    /// Where a unit comes from, as a badge. Tells same-named units apart.
    fn origin_column() -> ColumnViewColumn {
        if let Some(display) = gtk::gdk::Display::default() {
            let provider = gtk::CssProvider::new();
            provider.load_from_string(ORIGIN_CSS);
            gtk::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let factory = SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let badge = Label::builder()
                .halign(Align::Start)
                .valign(Align::Center)
                .css_classes(["origin-badge", "caption"])
                .build();
            item.downcast_ref::<gtk::ListItem>()
                .expect("ListItem")
                .set_child(Some(&badge));
        });
        factory.connect_bind(move |_, item| {
            let list_item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let unit = list_item.item().and_downcast::<UnitObject>();
            let badge = list_item.child().and_downcast::<Label>();
            if let (Some(unit), Some(badge)) = (unit, badge) {
                badge.set_label(unit.category().origin());
            }
        });

        let sorter = CustomSorter::new(|a, b| {
            let origin = |o: &gtk::glib::Object| {
                o.downcast_ref::<UnitObject>()
                    .map(|u| u.category().origin())
            };
            origin(a).cmp(&origin(b)).into()
        });

        ColumnViewColumn::builder()
            .title("Origin")
            .factory(&factory)
            .fixed_width(110)
            .sorter(&sorter)
            .resizable(true)
            .build()
    }

    /// ActiveState as a colored symbolic icon (tooltip keeps the text value).
    fn active_icon_column() -> ColumnViewColumn {
        let factory = SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let image = Image::builder()
                .icon_name("dialog-question-symbolic")
                .pixel_size(16)
                .halign(Align::Start)
                .valign(Align::Center)
                .build();
            item.downcast_ref::<gtk::ListItem>()
                .expect("ListItem")
                .set_child(Some(&image));
        });

        factory.connect_bind(move |_, item| {
            let list_item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let Some(obj) = list_item.item() else { return };
            let Some(unit) = obj.downcast_ref::<UnitObject>() else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            let Ok(image) = child.downcast::<Image>() else {
                return;
            };

            let summary = unit.summary();
            image.set_icon_name(Some(active_state_icon(&summary.active_state)));
            image.set_tooltip_text(Some(&summary.active_state));
            apply_tone(&image, active_state_icon_tone(&summary));
        });

        let sorter = CustomSorter::new(|a, b| {
            let a = a.downcast_ref::<UnitObject>().map(|u| u.active_state());
            let b = b.downcast_ref::<UnitObject>().map(|u| u.active_state());
            match (a, b) {
                (Some(a), Some(b)) => a.cmp(&b).into(),
                _ => gtk::Ordering::Equal,
            }
        });

        ColumnViewColumn::builder()
            .title("Active")
            .factory(&factory)
            .expand(false)
            .fixed_width(72)
            .sorter(&sorter)
            .resizable(true)
            .build()
    }

    /// Running indicator as a non-interactive checkbox.
    fn running_checkbox_column() -> ColumnViewColumn {
        let factory = SignalListItemFactory::new();
        factory.connect_setup(move |_, item| {
            let check = CheckButton::builder()
                .halign(Align::Start)
                .valign(Align::Center)
                .can_focus(false)
                .can_target(false)
                .build();
            // Display-only: still looks like a normal checkbox, but does not receive input.
            item.downcast_ref::<gtk::ListItem>()
                .expect("ListItem")
                .set_child(Some(&check));
        });

        factory.connect_bind(move |_, item| {
            let list_item = item.downcast_ref::<gtk::ListItem>().expect("ListItem");
            let Some(obj) = list_item.item() else { return };
            let Some(unit) = obj.downcast_ref::<UnitObject>() else {
                return;
            };
            let Some(child) = list_item.child() else {
                return;
            };
            let Ok(check) = child.downcast::<CheckButton>() else {
                return;
            };

            let running = unit.active_state() == "active";
            check.set_active(running);
            check.set_tooltip_text(Some(if running { "Running" } else { "Not running" }));
        });

        let sorter = CustomSorter::new(|a, b| {
            let a_run = a
                .downcast_ref::<UnitObject>()
                .map(|u| u.active_state() == "active")
                .unwrap_or(false);
            let b_run = b
                .downcast_ref::<UnitObject>()
                .map(|u| u.active_state() == "active")
                .unwrap_or(false);
            a_run.cmp(&b_run).into()
        });

        ColumnViewColumn::builder()
            .title("Running")
            .factory(&factory)
            .expand(false)
            .fixed_width(80)
            .sorter(&sorter)
            .resizable(true)
            .build()
    }

    /// Replace the list contents.
    ///
    /// The scroll position is kept. When `select` is set, that unit is re-selected after rebuild so the
    /// highlight stays on the service whose detail panel is open.
    pub fn set_units(&self, units: Vec<UnitSummary>, select: Option<&UnitId>) {
        self.suppress_selection.set(true);
        let count = units.len() as u32;
        let scroll_offset = self.column_view.vadjustment().map(|adj| adj.value());
        let rows: Vec<UnitObject> = units.into_iter().map(UnitObject::new).collect();
        self.store.splice(0, self.store.n_items(), &rows);
        self.total_count.set(count);
        self.filter.changed(FilterChange::Different);
        self.refresh_status();

        if let Some(id) = select {
            let _ = self.select_by_id(id);
        } else {
            self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        }
        self.suppress_selection.set(false);

        // Replacing the rows resets the scroll position; keep the user's place.
        if let (Some(adj), Some(offset)) = (self.column_view.vadjustment(), scroll_offset) {
            adj.set_value(offset);
        }
    }

    pub fn set_status(&self, text: &str) {
        self.status_label.set_label(text);
    }

    /// Select (highlight) the row for the given unit. Returns whether found.
    ///
    /// Deliberately does not scroll: with `single_click_activate`, GTK selects rows
    /// on hover, so the window restores the open unit's highlight while the user is
    /// scrolling. Scrolling here would pull the list back to that unit.
    pub fn select_by_id(&self, id: &UnitId) -> bool {
        let n = self.selection.n_items();
        for i in 0..n {
            let matches = self
                .selection
                .item(i)
                .and_then(|o| o.downcast::<UnitObject>().ok())
                .is_some_and(|u| u.id() == *id);
            if matches {
                if self.selection.selected() != i {
                    self.suppress_selection.set(true);
                    self.selection.set_selected(i);
                    self.suppress_selection.set(false);
                }
                return true;
            }
        }
        false
    }

    /// Scroll to a unit the user did not click, e.g. after jumping from a timer.
    pub fn scroll_to_unit(&self, id: &UnitId) {
        let position = (0..self.selection.n_items()).find(|i| {
            self.selection
                .item(*i)
                .and_downcast::<UnitObject>()
                .is_some_and(|u| u.id() == *id)
        });
        if let Some(position) = position {
            self.column_view
                .scroll_to(position, None, gtk::ListScrollFlags::NONE, None);
        }
    }

    /// Clear the list highlight without treating it as a user unselect when suppressed.
    pub fn unselect(&self) {
        self.suppress_selection.set(true);
        self.selection.set_selected(gtk::INVALID_LIST_POSITION);
        self.suppress_selection.set(false);
    }

    pub fn connect_selection_changed<F: Fn(Option<UnitSummary>) + 'static>(&self, f: F) {
        let f = Rc::new(f);
        let suppress = self.suppress_selection.clone();
        let f_sel = f.clone();
        let suppress_sel = suppress.clone();
        self.selection.connect_selection_changed(move |sel, _, _| {
            if suppress_sel.get() {
                return;
            }
            let unit = sel
                .selected_item()
                .and_then(|o| o.downcast::<UnitObject>().ok())
                .map(|u| u.summary());
            f_sel(unit);
        });
        self.selection
            .connect_notify_local(Some("selected-item"), move |sel, _| {
                if suppress.get() {
                    return;
                }
                let unit = sel
                    .selected_item()
                    .and_then(|o| o.downcast::<UnitObject>().ok())
                    .map(|u| u.summary());
                f(unit);
            });
    }

    /// Fired when a row is activated (single-click with `single_click_activate`).
    ///
    /// Useful when the same row is clicked again: selection does not change, but
    /// the caller may still want to re-open a collapsed detail panel.
    pub fn connect_unit_activated<F: Fn(UnitSummary) + 'static>(&self, f: F) {
        let selection = self.selection.clone();
        self.column_view.connect_activate(move |_, position| {
            let unit = selection
                .item(position)
                .and_then(|o| o.downcast::<UnitObject>().ok())
                .map(|u| u.summary());
            if let Some(unit) = unit {
                f(unit);
            }
        });
    }

    pub fn selected_unit(&self) -> Option<UnitSummary> {
        self.selection
            .selected_item()
            .and_then(|o| o.downcast::<UnitObject>().ok())
            .map(|u| u.summary())
    }
}

impl Default for ServiceListPage {
    fn default() -> Self {
        Self::new()
    }
}
