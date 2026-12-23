// SPDX-License-Identifier: GPL-3.0-or-later
//! The tabs of a window: a notebook whose pages are folder views, hidden while there is only
//! one. Which index goes where is decided by [`linder_core::tabs`].

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use gtk4::prelude::*;
use linder_core::{Location, tabs};

use crate::columns_view::ColumnsView;
use crate::dnd;
use crate::i18n::tr;

struct Tab {
    view: ColumnsView,
    label: gtk4::Label,
}

type Factory = Rc<dyn Fn(Location) -> ColumnsView>;
type ViewListener = Rc<dyn Fn(&ColumnsView)>;
/// Told which view was the last one when the last tab closes.
type EmptyListener = Rc<dyn Fn(&ColumnsView)>;

struct Inner {
    notebook: gtk4::Notebook,
    tabs: RefCell<Vec<Tab>>,
    factory: RefCell<Option<Factory>>,
    on_switch: RefCell<Vec<ViewListener>>,
    on_empty: RefCell<Option<EmptyListener>>,
    on_drop: RefCell<Option<dnd::Dropper>>,
    /// Set while tabs are added or removed, when the notebook's own switching must be ignored.
    quiet: Cell<bool>,
}

/// The tabs of one window. Clones share the same tabs.
#[derive(Clone)]
pub struct Tabs(Rc<Inner>);

#[derive(Clone)]
pub struct WeakTabs(Weak<Inner>);

impl WeakTabs {
    pub fn upgrade(&self) -> Option<Tabs> {
        self.0.upgrade().map(Tabs)
    }
}

impl Tabs {
    pub fn new() -> Self {
        let notebook = gtk4::Notebook::builder()
            .show_border(false)
            .scrollable(true)
            .show_tabs(false)
            .vexpand(true)
            .hexpand(true)
            .build();
        notebook.add_css_class("linder-tabs");
        let tabs = Self(Rc::new(Inner {
            notebook,
            tabs: RefCell::new(Vec::new()),
            factory: RefCell::new(None),
            on_switch: RefCell::new(Vec::new()),
            on_empty: RefCell::new(None),
            on_drop: RefCell::new(None),
            quiet: Cell::new(false),
        }));
        let weak = tabs.downgrade();
        tabs.0.notebook.connect_switch_page(move |_, _, index| {
            let Some(tabs) = weak.upgrade() else { return };
            if tabs.0.quiet.get() {
                return;
            }
            let view = tabs
                .0
                .tabs
                .borrow()
                .get(index as usize)
                .map(|t| t.view.clone());
            if let Some(view) = view {
                tabs.announce(&view);
            }
        });
        tabs
    }

    fn announce(&self, view: &ColumnsView) {
        let listeners: Vec<ViewListener> = self.0.on_switch.borrow().clone();
        for listener in listeners {
            listener(view);
        }
    }

    pub fn downgrade(&self) -> WeakTabs {
        WeakTabs(Rc::downgrade(&self.0))
    }

    pub fn widget(&self) -> &gtk4::Notebook {
        &self.0.notebook
    }

    /// How a new tab's view is made (given the folder it opens at).
    pub fn set_factory(&self, factory: impl Fn(Location) -> ColumnsView + 'static) {
        *self.0.factory.borrow_mut() = Some(Rc::new(factory));
    }

    /// A button at the end of the tab strip, for making a new tab.
    pub fn set_add_button(&self, button: &gtk4::Button) {
        self.0
            .notebook
            .set_action_widget(button, gtk4::PackType::End);
    }

    /// Called when another tab becomes the active one.
    pub fn connect_switched(&self, f: impl Fn(&ColumnsView) + 'static) {
        self.0.on_switch.borrow_mut().push(Rc::new(f));
    }

    /// Called when the last tab has been closed, with the view it had.
    pub fn connect_empty(&self, f: impl Fn(&ColumnsView) + 'static) {
        *self.0.on_empty.borrow_mut() = Some(Rc::new(f));
    }

    pub fn len(&self) -> usize {
        self.0.tabs.borrow().len()
    }

    pub fn views(&self) -> Vec<ColumnsView> {
        self.0
            .tabs
            .borrow()
            .iter()
            .map(|t| t.view.clone())
            .collect()
    }

    /// The position of the active tab.
    pub fn active_position(&self) -> Option<usize> {
        self.active_index()
    }

    fn active_index(&self) -> Option<usize> {
        self.0.notebook.current_page().map(|p| p as usize)
    }

    pub fn active_view(&self) -> Option<ColumnsView> {
        let index = self.active_index()?;
        self.0.tabs.borrow().get(index).map(|t| t.view.clone())
    }

    /// Opens a tab at `location`, right after the active one, and switches to it.
    pub fn add(&self, location: Location) {
        let factory = self.0.factory.borrow().clone();
        let Some(factory) = factory else { return };
        let view = factory(location);
        let label = gtk4::Label::builder()
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            // Without a minimum width the notebook shrinks a long name to just “…”.
            .width_chars(10)
            .max_width_chars(24)
            .build();
        label.set_text(&crate::pathbar::describe(view.place().current_dir()).1);
        let position = tabs::insert_position(self.active_index(), self.len());
        self.0.quiet.set(true);
        self.0.tabs.borrow_mut().insert(
            position,
            Tab {
                view: view.clone(),
                label: label.clone(),
            },
        );
        let tab_label = self.tab_label(&label, view.widget().clone().upcast());
        self.wire_drops(&tab_label, &view);
        self.0.notebook.insert_page(
            view.widget(),
            Some(&tab_label),
            Some(u32::try_from(position).unwrap_or(0)),
        );
        self.0
            .notebook
            .set_current_page(u32::try_from(position).ok());
        self.0.quiet.set(false);
        self.refresh_visibility();
        self.announce(&view);
    }

    /// Files can be dropped on a tab, into the folder it shows; resting on it switches to it.
    fn wire_drops(&self, label: &gtk4::Box, view: &ColumnsView) {
        dnd::add_target(
            label,
            {
                let view = view.downgrade();
                move || {
                    let view = view.upgrade()?;
                    dnd::dest_for(view.place().current_dir())
                }
            },
            {
                let weak = self.downgrade();
                move |files, dest, mode| {
                    let callback = weak.upgrade().and_then(|t| t.0.on_drop.borrow().clone());
                    if let Some(callback) = callback {
                        callback(files, dest, mode);
                    }
                }
            },
        );
        let (weak, page) = (self.downgrade(), view.widget().downgrade());
        dnd::on_hover(label, std::time::Duration::from_millis(500), move || {
            if let (Some(tabs), Some(page)) = (weak.upgrade(), page.upgrade())
                && let Some(index) = tabs.0.notebook.page_num(&page)
            {
                tabs.select(index as usize);
            }
        });
    }

    /// Calls `f` for files dropped on a tab.
    pub fn connect_drop(&self, f: dnd::Dropper) {
        *self.0.on_drop.borrow_mut() = Some(f);
    }

    /// The label of a tab: its name, a close button, and middle-click to close.
    fn tab_label(&self, label: &gtk4::Label, page: gtk4::Widget) -> gtk4::Box {
        let close = gtk4::Button::from_icon_name("window-close-symbolic");
        close.add_css_class("flat");
        close.add_css_class("circular");
        close.set_tooltip_text(Some(&tr("Close Tab")));
        crate::a11y::label(&close, &tr("Close Tab"));
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        row.append(label);
        row.append(&close);
        let weak = self.downgrade();
        let close_page = Rc::new({
            let page = page.downgrade();
            move || {
                if let (Some(tabs), Some(page)) = (weak.upgrade(), page.upgrade()) {
                    tabs.close_page(&page);
                }
            }
        });
        close.connect_clicked({
            let close_page = close_page.clone();
            move |_| close_page()
        });
        let middle = gtk4::GestureClick::builder().button(2).build();
        middle.connect_released(move |_, _, _, _| close_page());
        row.add_controller(middle);
        row
    }

    fn close_page(&self, page: &gtk4::Widget) {
        if let Some(index) = self.0.notebook.page_num(page) {
            self.close(index as usize);
        }
    }

    /// Closes a tab. Closing the last one tells whoever is listening.
    pub fn close(&self, index: usize) {
        let len = self.len();
        if index >= len {
            return;
        }
        let active = self.active_index().unwrap_or(0);
        let closed_view = self.0.tabs.borrow().get(index).map(|t| t.view.clone());
        let next = tabs::active_after_close(len, index, active);
        self.0.quiet.set(true);
        self.0.tabs.borrow_mut().remove(index);
        self.0.notebook.remove_page(u32::try_from(index).ok());
        if let Some(next) = next {
            self.0.notebook.set_current_page(u32::try_from(next).ok());
        }
        self.0.quiet.set(false);
        match next {
            Some(next) => {
                self.refresh_visibility();
                let view = self.0.tabs.borrow().get(next).map(|t| t.view.clone());
                if let Some(view) = view {
                    self.announce(&view);
                }
            }
            None => {
                let on_empty = self.0.on_empty.borrow().clone();
                if let (Some(on_empty), Some(view)) = (on_empty, closed_view) {
                    on_empty(&view);
                }
            }
        }
    }

    pub fn close_active(&self) {
        if let Some(index) = self.active_index() {
            self.close(index);
        }
    }

    pub fn select(&self, index: usize) {
        if index < self.len() {
            self.0.notebook.set_current_page(u32::try_from(index).ok());
        }
    }

    /// The next (`1`) or previous (`-1`) tab, wrapping around.
    pub fn step(&self, steps: isize) {
        if let Some(active) = self.active_index() {
            self.select(tabs::step(active, self.len(), steps));
        }
    }

    /// Tab number `n`, counting from 1.
    pub fn go_to(&self, n: u8) {
        if let Some(index) = tabs::nth(n, self.len()) {
            self.select(index);
        }
    }

    /// Shows `name` on the tab of `view`.
    pub fn set_title(&self, view: &ColumnsView, name: &str) {
        for tab in self.0.tabs.borrow().iter() {
            if tab.view.widget() == view.widget() {
                tab.label.set_text(name);
                tab.label.set_tooltip_text(Some(name));
            }
        }
    }

    fn refresh_visibility(&self) {
        self.0.notebook.set_show_tabs(self.len() > 1);
    }
}
