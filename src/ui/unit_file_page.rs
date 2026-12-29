//! Unit file tab: shows a unit's files and edits the one that may be changed.

use gtk4::prelude::*;
use gtk4::{self as gtk, Align, Label, Orientation, TextView, WrapMode};
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;

use crate::models::UnitKind;
use crate::services::{EditTarget, UnitFile, UnitFiles};

type SaveHandlers = RefCell<Vec<Box<dyn Fn(UnitFiles, String)>>>;
type FilesHandlers = RefCell<Vec<Box<dyn Fn(UnitFiles)>>>;
type PlainHandlers = RefCell<Vec<Box<dyn Fn()>>>;

#[derive(Default)]
struct State {
    files: RefCell<Option<UnitFiles>>,
    editing: Cell<bool>,
    /// Editor text when editing started, to detect unsaved changes.
    baseline: RefCell<String>,
    save_handlers: SaveHandlers,
    remove_handlers: FilesHandlers,
    cancel_handlers: PlainHandlers,
}

/// Cloning yields another handle to the same page.
#[derive(Clone)]
pub struct UnitFilePage {
    pub widget: gtk::Stack,
    message: adw::StatusPage,
    file_list: gtk::Box,
    read_only_hint: Label,
    view_actions: gtk::Box,
    edit_btn: gtk::Button,
    remove_btn: gtk::Button,
    editor: gtk::Box,
    target_label: Label,
    text: TextView,
    save_btn: gtk::Button,
    cancel_btn: gtk::Button,
    state: Rc<State>,
}

/// Text to start from when the target file does not exist yet.
fn new_override_text(name: &str) -> String {
    let section = match UnitKind::from_name(name) {
        Some(UnitKind::Timer) => "Timer",
        Some(UnitKind::Socket) => "Socket",
        Some(UnitKind::Path) => "Path",
        _ => "Service",
    };
    format!("# Settings here are added to {name}.\n[{section}]\n")
}

fn initial_text(name: &str, target: &EditTarget) -> String {
    target
        .original
        .clone()
        .unwrap_or_else(|| new_override_text(name))
}

fn mono_view(editable: bool) -> TextView {
    TextView::builder()
        .monospace(true)
        .editable(editable)
        .cursor_visible(editable)
        .wrap_mode(WrapMode::WordChar)
        .top_margin(8)
        .bottom_margin(8)
        .left_margin(8)
        .right_margin(8)
        .build()
}

fn path_label(path: &Path) -> Label {
    let text = path.display().to_string();
    Label::builder()
        .label(&text)
        .tooltip_text(&text)
        .css_classes(["caption-heading"])
        .xalign(0.0)
        .hexpand(true)
        .selectable(true)
        .ellipsize(gtk::pango::EllipsizeMode::Start)
        .build()
}

impl UnitFilePage {
    pub fn new() -> Self {
        let message = adw::StatusPage::builder()
            .icon_name("text-x-generic-symbolic")
            .title("Nothing selected")
            .build();

        let edit_btn = gtk::Button::with_label("Edit");
        let remove_btn = gtk::Button::builder()
            .label("Remove Override")
            .css_classes(["destructive-action"])
            .build();
        let view_actions = gtk::Box::new(Orientation::Horizontal, 8);
        view_actions.append(&edit_btn);
        view_actions.append(&remove_btn);

        let read_only_hint = Label::builder()
            .css_classes(["dimmed", "caption"])
            .xalign(0.0)
            .wrap(true)
            .build();

        let target_label = Label::builder()
            .css_classes(["caption"])
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .build();
        let text = mono_view(true);
        let editor_scroll = gtk::ScrolledWindow::builder()
            .child(&text)
            .min_content_height(260)
            .css_classes(["card"])
            .build();
        let save_btn = gtk::Button::builder()
            .label("Save")
            .css_classes(["suggested-action"])
            .build();
        let cancel_btn = gtk::Button::with_label("Cancel");
        let editor_actions = gtk::Box::new(Orientation::Horizontal, 8);
        editor_actions.set_halign(Align::End);
        editor_actions.append(&cancel_btn);
        editor_actions.append(&save_btn);
        let editor = gtk::Box::new(Orientation::Vertical, 8);
        editor.append(&target_label);
        editor.append(&editor_scroll);
        editor.append(&editor_actions);

        let file_list = gtk::Box::new(Orientation::Vertical, 12);

        let content = gtk::Box::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.append(&view_actions);
        content.append(&read_only_hint);
        content.append(&editor);
        content.append(&file_list);
        let scrolled = gtk::ScrolledWindow::builder()
            .child(&content)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .build();

        let stack = gtk::Stack::new();
        stack.add_named(&message, Some("message"));
        stack.add_named(&scrolled, Some("files"));

        let page = Self {
            widget: stack,
            message,
            file_list,
            read_only_hint,
            view_actions,
            edit_btn,
            remove_btn,
            editor,
            target_label,
            text,
            save_btn,
            cancel_btn,
            state: Rc::default(),
        };
        page.connect_buttons();
        page.clear();
        page
    }

    fn connect_buttons(&self) {
        let page = self.clone();
        self.edit_btn.connect_clicked(move |_| page.start_editing());

        let page = self.clone();
        self.text.buffer().connect_changed(move |_| {
            page.save_btn.set_sensitive(page.is_dirty());
        });

        let page = self.clone();
        self.save_btn.connect_clicked(move |_| {
            let Some(files) = page.state.files.borrow().clone() else {
                return;
            };
            for handler in page.state.save_handlers.borrow().iter() {
                handler(files.clone(), page.editor_text());
            }
        });

        let page = self.clone();
        self.remove_btn.connect_clicked(move |_| {
            let Some(files) = page.state.files.borrow().clone() else {
                return;
            };
            for handler in page.state.remove_handlers.borrow().iter() {
                handler(files.clone());
            }
        });

        let state = self.state.clone();
        self.cancel_btn.connect_clicked(move |_| {
            for handler in state.cancel_handlers.borrow().iter() {
                handler();
            }
        });
    }

    fn editor_text(&self) -> String {
        let buffer = self.text.buffer();
        let (start, end) = buffer.bounds();
        buffer.text(&start, &end, true).to_string()
    }

    pub fn is_editing(&self) -> bool {
        self.state.editing.get()
    }

    /// Whether leaving now would lose text the user typed.
    pub fn is_dirty(&self) -> bool {
        self.is_editing() && self.editor_text() != *self.state.baseline.borrow()
    }

    fn start_editing(&self) {
        let files = self.state.files.borrow().clone();
        let Some(UnitFiles {
            id,
            target: Ok(target),
            ..
        }) = files
        else {
            return;
        };
        let text = initial_text(&id.name, &target);
        *self.state.baseline.borrow_mut() = text.clone();
        self.state.editing.set(true);
        self.target_label
            .set_label(&format!("Editing {}", target.path.display()));
        self.text.buffer().set_text(&text);
        self.save_btn.set_sensitive(false);
        self.set_busy(false);
        self.update_mode();
        self.text.grab_focus();
    }

    /// Leave the editor and drop its text.
    pub fn stop_editing(&self) {
        self.state.editing.set(false);
        self.text.buffer().set_text("");
        self.update_mode();
    }

    /// Lock the editor while a save is running.
    pub fn set_busy(&self, busy: bool) {
        self.text.set_editable(!busy);
        self.cancel_btn.set_sensitive(!busy);
        self.view_actions.set_sensitive(!busy);
        self.save_btn
            .set_label(if busy { "Saving…" } else { "Save" });
        self.save_btn.set_sensitive(!busy && self.is_dirty());
    }

    fn update_mode(&self) {
        let editing = self.is_editing();
        let files = self.state.files.borrow();
        let target = files.as_ref().map(|files| &files.target);
        self.editor.set_visible(editing);
        self.view_actions
            .set_visible(!editing && matches!(target, Some(Ok(_))));
        match target {
            Some(Ok(target)) => {
                self.read_only_hint.set_visible(false);
                self.edit_btn
                    .set_tooltip_text(Some(&format!("Edit {}", target.path.display())));
                self.remove_btn
                    .set_visible(target.is_override && target.original.is_some());
            }
            Some(Err(reason)) => {
                self.read_only_hint.set_label(reason);
                self.read_only_hint.set_visible(true);
            }
            None => {}
        }
    }

    fn show_message(&self, title: &str, description: &str) {
        self.message.set_title(title);
        self.message
            .set_description(Some(gtk::glib::markup_escape_text(description).as_str()));
        self.widget.set_visible_child_name("message");
    }

    pub fn clear(&self) {
        self.state.files.replace(None);
        self.stop_editing();
        self.set_busy(false);
        self.show_message("Nothing selected", "");
    }

    pub fn set_loading(&self) {
        self.show_message("Loading…", "");
    }

    pub fn set_error(&self, error: &str) {
        self.show_message("Could not read the unit files", error);
    }

    pub fn set_files(&self, files: UnitFiles) {
        while let Some(child) = self.file_list.first_child() {
            self.file_list.remove(&child);
        }
        for file in &files.files {
            self.file_list.append(&Self::file_widget(file));
        }
        self.state.files.replace(Some(files));
        self.set_busy(false);
        self.update_mode();
        self.widget.set_visible_child_name("files");
    }

    fn file_widget(file: &UnitFile) -> gtk::Box {
        let header = gtk::Box::new(Orientation::Horizontal, 8);
        header.append(&path_label(&file.path));

        let view = mono_view(false);
        match &file.content {
            Ok(content) => {
                view.buffer().set_text(content.trim_end());
                let copy_btn = gtk::Button::builder()
                    .icon_name("edit-copy-symbolic")
                    .tooltip_text("Copy file contents")
                    .css_classes(["flat"])
                    .build();
                let content = content.clone();
                copy_btn.connect_clicked(move |btn| btn.clipboard().set_text(&content));
                header.append(&copy_btn);
            }
            Err(error) => view
                .buffer()
                .set_text(&format!("Cannot read this file: {error}")),
        }

        let frame = gtk::Box::new(Orientation::Vertical, 0);
        frame.add_css_class("card");
        frame.set_overflow(gtk::Overflow::Hidden);
        frame.append(&view);

        let widget = gtk::Box::new(Orientation::Vertical, 4);
        widget.append(&header);
        widget.append(&frame);
        widget
    }

    /// Save clicked: receives the files as loaded and the new text.
    pub fn connect_save<F: Fn(UnitFiles, String) + 'static>(&self, f: F) {
        self.state.save_handlers.borrow_mut().push(Box::new(f));
    }

    pub fn connect_remove_override<F: Fn(UnitFiles) + 'static>(&self, f: F) {
        self.state.remove_handlers.borrow_mut().push(Box::new(f));
    }

    pub fn connect_cancel<F: Fn() + 'static>(&self, f: F) {
        self.state.cancel_handlers.borrow_mut().push(Box::new(f));
    }
}

impl Default for UnitFilePage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_overrides_start_with_the_matching_section() {
        assert!(new_override_text("a.service").contains("[Service]"));
        assert!(new_override_text("a.timer").contains("[Timer]"));
        assert!(new_override_text("a.socket").contains("[Socket]"));
        assert!(new_override_text("a.path").contains("[Path]"));
    }
}
