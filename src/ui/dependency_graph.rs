//! Dependency graph dialog: what needs a unit on the left, what it needs on the
//! right. Clicking a node moves it to the centre.

use gtk4::prelude::*;
use gtk4::{self as gtk, cairo, Align, Image, Label, Orientation};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use super::service_detail::{active_state_icon, active_state_tone, apply_tone};
use crate::models::{DependencyMap, Neighbour, RelationKind, UnitId, UnitKind};
use crate::utils::{fold, graph_layout, GraphLayout, Point, NODE_HEIGHT, NODE_WIDTH};

type UnitHandlers = RefCell<Vec<Box<dyn Fn(UnitId)>>>;

const LEGEND: [(RelationKind, &str); 4] = [
    (RelationKind::Required, "Required"),
    (RelationKind::Wanted, "Wanted"),
    (RelationKind::Associated, "Stops with or activates"),
    (RelationKind::Conflict, "Conflicts"),
];

#[derive(Default)]
struct State {
    /// Unit in the centre, or being loaded into it.
    current: RefCell<Option<UnitId>>,
    history: RefCell<Vec<UnitId>>,
    map: RefCell<Option<DependencyMap>>,
    left_expanded: Cell<bool>,
    right_expanded: Cell<bool>,
    load_handlers: UnitHandlers,
    open_handlers: UnitHandlers,
}

/// Cloning yields another handle to the same dialog.
#[derive(Clone)]
pub struct DependencyGraph {
    dialog: adw::Dialog,
    title: adw::WindowTitle,
    back_btn: gtk::Button,
    open_btn: gtk::Button,
    groupings: gtk::CheckButton,
    stack: gtk::Stack,
    message: adw::StatusPage,
    canvas_scroll: gtk::ScrolledWindow,
    state: Rc<State>,
}

/// Nodes of one column after filtering and folding.
struct Column<'a> {
    shown: Vec<&'a Neighbour>,
    /// Folded nodes behind the "more" button.
    more: usize,
}

impl<'a> Column<'a> {
    fn new(neighbours: &'a [Neighbour], groupings: bool, expanded: bool) -> Self {
        let mut shown: Vec<&Neighbour> = neighbours
            .iter()
            .filter(|n| groupings || !n.is_grouping())
            .collect();
        let (visible, more) = fold(shown.len(), expanded);
        shown.truncate(visible);
        Self { shown, more }
    }

    fn rows(&self) -> usize {
        self.shown.len() + usize::from(self.more > 0)
    }
}

/// One line between two nodes, pointing at the unit that is needed.
struct Edge {
    from: Point,
    to: Point,
    kind: RelationKind,
}

fn edges(layout: &GraphLayout, left: &Column, right: &Column) -> Vec<Edge> {
    let into = |p: &Point| Point {
        x: p.x,
        y: p.y + NODE_HEIGHT / 2.0,
    };
    let out_of = |p: &Point| Point {
        x: p.x + NODE_WIDTH,
        y: p.y + NODE_HEIGHT / 2.0,
    };
    let left = layout.left.iter().zip(&left.shown).map(|(p, n)| Edge {
        from: out_of(p),
        to: into(&layout.center),
        kind: n.kind,
    });
    let right = layout.right.iter().zip(&right.shown).map(|(p, n)| Edge {
        from: out_of(&layout.center),
        to: into(p),
        kind: n.kind,
    });
    left.chain(right).collect()
}

/// Line colour and dash pattern. `color` is the theme's text colour.
fn style_line(cr: &cairo::Context, kind: RelationKind, color: &gtk::gdk::RGBA) {
    let (r, g, b) = (
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
    );
    match kind {
        RelationKind::Required => cr.set_source_rgba(r, g, b, 0.75),
        RelationKind::Wanted => cr.set_source_rgba(r, g, b, 0.5),
        RelationKind::Associated => cr.set_source_rgba(0.21, 0.52, 0.89, 0.9),
        RelationKind::Conflict => cr.set_source_rgba(0.88, 0.11, 0.14, 0.9),
    }
    cr.set_line_width(if kind == RelationKind::Required {
        2.0
    } else {
        1.5
    });
    match kind {
        RelationKind::Required => cr.set_dash(&[], 0.0),
        RelationKind::Wanted => cr.set_dash(&[7.0, 5.0], 0.0),
        RelationKind::Associated => cr.set_dash(&[], 0.0),
        RelationKind::Conflict => cr.set_dash(&[2.0, 4.0], 0.0),
    }
}

fn draw_edge(cr: &cairo::Context, edge: &Edge, color: &gtk::gdk::RGBA) -> Result<(), cairo::Error> {
    const ARROW: f64 = 7.0;
    style_line(cr, edge.kind, color);
    let tip = edge.to.x - 2.0;
    let bend = (edge.to.x - edge.from.x) / 2.0;
    cr.move_to(edge.from.x, edge.from.y);
    cr.curve_to(
        edge.from.x + bend,
        edge.from.y,
        edge.to.x - bend,
        edge.to.y,
        tip - ARROW,
        edge.to.y,
    );
    cr.stroke()?;
    cr.move_to(tip, edge.to.y);
    cr.line_to(tip - ARROW, edge.to.y - ARROW / 1.6);
    cr.line_to(tip - ARROW, edge.to.y + ARROW / 1.6);
    cr.close_path();
    cr.fill()
}

/// Icon, name and caption of a node, at a fixed size.
fn node_content(name: &str, active_state: &str, caption: &str) -> gtk::Box {
    let icon = Image::builder()
        .icon_name(active_state_icon(active_state))
        .pixel_size(16)
        .valign(Align::Center)
        .margin_start(8)
        .build();
    apply_tone(&icon, active_state_tone(active_state));

    // One character wide by default, so long names cannot stretch the node.
    let line = |text: &str, classes: &[&str]| {
        Label::builder()
            .label(text)
            .css_classes(classes.to_vec())
            .xalign(0.0)
            .hexpand(true)
            .max_width_chars(1)
            .ellipsize(gtk::pango::EllipsizeMode::Middle)
            .build()
    };
    let text = gtk::Box::new(Orientation::Vertical, 0);
    text.set_valign(Align::Center);
    text.set_margin_end(8);
    text.append(&line(name, &["caption-heading"]));
    text.append(&line(caption, &["caption", "dimmed"]));

    let content = gtk::Box::new(Orientation::Horizontal, 8);
    content.append(&icon);
    content.append(&text);
    content
}

fn put(canvas: &gtk::Fixed, node: &impl IsA<gtk::Widget>, at: Point) {
    node.set_size_request(NODE_WIDTH as i32, NODE_HEIGHT as i32);
    canvas.put(node, at.x, at.y);
}

impl DependencyGraph {
    pub fn new() -> Self {
        let title = adw::WindowTitle::new("Dependencies", "");
        let back_btn = gtk::Button::builder()
            .icon_name("go-previous-symbolic")
            .tooltip_text("Back")
            .sensitive(false)
            .build();
        let open_btn = gtk::Button::builder()
            .label("Open")
            .tooltip_text("Show this unit in the list")
            .build();
        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&title));
        header.pack_start(&back_btn);
        header.pack_end(&open_btn);

        let message = adw::StatusPage::new();
        let canvas_scroll = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .build();
        let stack = gtk::Stack::new();
        stack.add_named(&message, Some("message"));
        stack.add_named(&canvas_scroll, Some("graph"));

        let groupings = gtk::CheckButton::with_label("Show targets and slices");
        let bottom = gtk::Box::new(Orientation::Horizontal, 18);
        bottom.set_margin_start(12);
        bottom.set_margin_end(12);
        bottom.set_margin_top(6);
        bottom.set_margin_bottom(6);
        bottom.append(&groupings);
        let legend = gtk::Box::new(Orientation::Horizontal, 14);
        legend.set_hexpand(true);
        legend.set_halign(Align::End);
        for (kind, text) in LEGEND {
            legend.append(&Self::legend_item(kind, text));
        }
        bottom.append(&legend);

        let note = Label::builder()
            .label("Arrows point to the unit that is needed or activated. Relations from units that are not loaded are unknown to systemd.")
            .css_classes(["caption", "dimmed"])
            .xalign(0.0)
            .wrap(true)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(8)
            .build();

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&stack));
        toolbar.add_bottom_bar(&bottom);
        toolbar.add_bottom_bar(&note);

        let dialog = adw::Dialog::builder()
            .title("Dependencies")
            .content_width(920)
            .content_height(720)
            .child(&toolbar)
            .build();

        let graph = Self {
            dialog,
            title,
            back_btn,
            open_btn,
            groupings,
            stack,
            message,
            canvas_scroll,
            state: Rc::default(),
        };
        graph.connect_controls();
        graph
    }

    fn legend_item(kind: RelationKind, text: &str) -> gtk::Box {
        let line = gtk::DrawingArea::builder()
            .content_width(28)
            .content_height(12)
            .valign(Align::Center)
            .build();
        line.set_draw_func(move |area, cr, width, height| {
            style_line(cr, kind, &area.color());
            cr.move_to(0.0, f64::from(height) / 2.0);
            cr.line_to(f64::from(width), f64::from(height) / 2.0);
            if let Err(e) = cr.stroke() {
                tracing::warn!(error = %e, "failed to draw the legend");
            }
        });
        let label = Label::builder()
            .label(text)
            .css_classes(["caption"])
            .build();
        let item = gtk::Box::new(Orientation::Horizontal, 6);
        item.append(&line);
        item.append(&label);
        item
    }

    fn connect_controls(&self) {
        let graph = self.clone();
        self.back_btn.connect_clicked(move |_| {
            let previous = graph.state.history.borrow_mut().pop();
            if let Some(id) = previous {
                graph.request(id);
            }
        });

        let graph = self.clone();
        self.open_btn.connect_clicked(move |_| {
            let Some(id) = graph.state.current.borrow().clone() else {
                return;
            };
            graph.dialog.close();
            for handler in graph.state.open_handlers.borrow().iter() {
                handler(id.clone());
            }
        });

        let graph = self.clone();
        self.groupings.connect_toggled(move |_| graph.render());
    }

    /// Show the dialog with `id` in the centre and a fresh history.
    pub fn present(&self, id: UnitId, parent: &impl IsA<gtk::Widget>) {
        self.state.history.borrow_mut().clear();
        self.request(id);
        self.dialog.present(Some(parent));
    }

    /// Move to a neighbour, remembering the current unit for Back.
    fn go_to(&self, name: &str) {
        let Some(current) = self.state.current.borrow().clone() else {
            return;
        };
        let next = UnitId {
            scope: current.scope,
            name: name.into(),
        };
        self.state.history.borrow_mut().push(current);
        self.request(next);
    }

    fn request(&self, id: UnitId) {
        self.back_btn
            .set_sensitive(!self.state.history.borrow().is_empty());
        self.open_btn
            .set_sensitive(UnitKind::from_name(&id.name).is_some());
        self.title.set_subtitle(&id.to_string());
        self.state.left_expanded.set(false);
        self.state.right_expanded.set(false);
        self.state.map.replace(None);
        self.state.current.replace(Some(id.clone()));
        self.show_message("Loading…", "");
        for handler in self.state.load_handlers.borrow().iter() {
            handler(id.clone());
        }
    }

    fn show_message(&self, title: &str, description: &str) {
        self.message.set_title(title);
        self.message
            .set_description(Some(gtk::glib::markup_escape_text(description).as_str()));
        self.stack.set_visible_child_name("message");
    }

    fn is_current(&self, id: &UnitId) -> bool {
        self.state.current.borrow().as_ref() == Some(id)
    }

    /// Show a loaded map, unless the user has moved on to another unit.
    pub fn set_map(&self, map: DependencyMap) {
        if self.is_current(&map.id) {
            self.state.map.replace(Some(map));
            self.render();
        }
    }

    pub fn set_error(&self, id: &UnitId, error: &str) {
        if self.is_current(id) {
            self.show_message("Could not read the dependencies", error);
        }
    }

    fn render(&self) {
        let map = self.state.map.borrow();
        let Some(map) = map.as_ref() else {
            return;
        };
        let grouping_count = map
            .dependents
            .iter()
            .chain(&map.dependencies)
            .filter(|n| n.is_grouping())
            .count();
        self.groupings
            .set_label(Some(&format!("Show targets and slices ({grouping_count})")));

        let groupings = self.groupings.is_active();
        let left = Column::new(&map.dependents, groupings, self.state.left_expanded.get());
        let right = Column::new(
            &map.dependencies,
            groupings,
            self.state.right_expanded.get(),
        );
        let layout = graph_layout(left.rows(), right.rows());

        let canvas = gtk::Fixed::new();
        canvas.set_halign(Align::Center);
        canvas.set_valign(Align::Center);
        let lines = gtk::DrawingArea::builder()
            .content_width(layout.width as i32)
            .content_height(layout.height as i32)
            .can_target(false)
            .build();
        let edges = edges(&layout, &left, &right);
        lines.set_draw_func(move |area, cr, _, _| {
            for edge in &edges {
                if let Err(e) = draw_edge(cr, edge, &area.color()) {
                    tracing::warn!(error = %e, "failed to draw a dependency");
                    return;
                }
            }
        });
        canvas.put(&lines, 0.0, 0.0);

        self.put_column(&canvas, &left, &layout.left, true);
        let caption = if map.dependents.is_empty() && map.dependencies.is_empty() {
            "No relations"
        } else {
            map.active_state.as_str()
        };
        let center = node_content(&map.id.name, &map.active_state, caption);
        center.set_tooltip_text(Some(&map.id.name));
        center.add_css_class("card");
        center.add_css_class("accent");
        put(&canvas, &center, layout.center);
        self.put_column(&canvas, &right, &layout.right, false);

        self.canvas_scroll.set_child(Some(&canvas));
        self.stack.set_visible_child_name("graph");
    }

    fn put_column(&self, canvas: &gtk::Fixed, column: &Column, places: &[Point], is_left: bool) {
        for (neighbour, place) in column.shown.iter().zip(places) {
            let relations = neighbour.properties.join(", ");
            let button = gtk::Button::builder()
                .child(&node_content(
                    &neighbour.name,
                    &neighbour.active_state,
                    &relations,
                ))
                .tooltip_text(format!(
                    "{}\n{} · {relations}",
                    neighbour.name, neighbour.active_state
                ))
                .build();
            let graph = self.clone();
            let name = neighbour.name.clone();
            button.connect_clicked(move |_| graph.go_to(&name));
            put(canvas, &button, *place);
        }
        if let (true, Some(place)) = (column.more > 0, places.last()) {
            let button = gtk::Button::with_label(&format!("+{} more", column.more));
            button.add_css_class("flat");
            let graph = self.clone();
            button.connect_clicked(move |_| {
                let expanded = if is_left {
                    &graph.state.left_expanded
                } else {
                    &graph.state.right_expanded
                };
                expanded.set(true);
                graph.render();
            });
            put(canvas, &button, *place);
        }
    }

    /// A unit needs loading; answer with [`Self::set_map`] or [`Self::set_error`].
    pub fn connect_load<F: Fn(UnitId) + 'static>(&self, f: F) {
        self.state.load_handlers.borrow_mut().push(Box::new(f));
    }

    /// Open clicked: show the unit in the main window.
    pub fn connect_open<F: Fn(UnitId) + 'static>(&self, f: F) {
        self.state.open_handlers.borrow_mut().push(Box::new(f));
    }
}

impl Default for DependencyGraph {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn neighbours(names: &[&str]) -> Vec<Neighbour> {
        names
            .iter()
            .map(|name| Neighbour {
                name: name.to_string(),
                kind: RelationKind::Wanted,
                properties: vec!["Wants"],
                active_state: "active".into(),
            })
            .collect()
    }

    #[test]
    fn targets_and_slices_are_hidden_unless_asked_for() {
        let all = neighbours(&["a.service", "basic.target", "system.slice"]);
        assert_eq!(Column::new(&all, false, false).rows(), 1);
        assert_eq!(Column::new(&all, true, false).rows(), 3);
    }

    #[test]
    fn folded_columns_get_one_extra_row_but_no_extra_edge() {
        let names: Vec<String> = (0..40).map(|i| format!("{i}.service")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let all = neighbours(&names);
        let right = Column::new(&all, false, false);
        let left = Column::new(&[], false, false);
        assert_eq!(right.rows(), right.shown.len() + 1);
        assert_eq!(right.shown.len() + right.more, 40);
        let layout = graph_layout(left.rows(), right.rows());
        assert_eq!(edges(&layout, &left, &right).len(), right.shown.len());
    }
}
