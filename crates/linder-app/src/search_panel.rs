// SPDX-License-Identifier: GPL-3.0-or-later
//! The search page that stands in for the columns: a field, a type filter and one list of
//! results (D-066).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use futures::future::{AbortHandle, abortable};
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use linder_core::backend::Backend;
use linder_core::keys::Action as KeyAction;
use linder_core::search::{self, Kind, Query};
use linder_core::{Entry, Location};

use crate::columns_view::Action;
use crate::entry_object::EntryObject;
use crate::i18n::tr;
use crate::keymap;
use crate::live_prefs::LivePrefs;
use crate::menu;
use crate::quick_look::Browsed;

/// What the window around the panel does for it.
pub struct Host {
    /// Do something with results; only the file manager's windows offer more than looking.
    pub act: Option<Rc<dyn Fn(Action)>>,
    /// Leave the search and select the item in the columns.
    pub reveal: Rc<dyn Fn(Entry)>,
    /// Leave the search.
    pub close: Rc<dyn Fn()>,
}

#[derive(Clone)]
pub struct SearchPanel(Rc<Inner>);

struct Inner {
    root_widget: gtk4::Box,
    field: gtk4::SearchEntry,
    kinds: gtk4::DropDown,
    list: gtk4::ListView,
    store: gio::ListStore,
    selection: gtk4::MultiSelection,
    status: gtk4::Label,
    backend: Rc<dyn Backend>,
    live: LivePrefs,
    /// The folder being searched.
    root: RefCell<Location>,
    running: RefCell<Option<AbortHandle>>,
    /// Counts searches, so that an older one says nothing more.
    turn: Cell<u64>,
    host: RefCell<Option<Host>>,
}

const KINDS: [Kind; 6] = [
    Kind::Any,
    Kind::Folders,
    Kind::Images,
    Kind::Video,
    Kind::Audio,
    Kind::Documents,
];

impl SearchPanel {
    pub fn new(backend: Rc<dyn Backend>, live: LivePrefs, host: Host) -> Self {
        let field = gtk4::SearchEntry::builder().hexpand(true).build();
        crate::a11y::label(&field, &tr("Search by name"));
        let names = [
            tr("Any type"),
            tr("Folders"),
            tr("Images"),
            tr("Video"),
            tr("Audio"),
            tr("Documents"),
        ];
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let kinds = gtk4::DropDown::from_strings(&names);
        let close = gtk4::Button::from_icon_name("window-close-symbolic");
        crate::a11y::label(&close, &tr("Close search"));
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        bar.set_margin_top(6);
        bar.set_margin_bottom(6);
        bar.set_margin_start(8);
        bar.set_margin_end(8);
        bar.append(&field);
        bar.append(&kinds);
        bar.append(&close);

        let store = gio::ListStore::new::<EntryObject>();
        let selection = gtk4::MultiSelection::new(Some(store.clone()));
        let status = gtk4::Label::builder()
            .css_classes(["dim-label"])
            .margin_top(4)
            .margin_bottom(4)
            .build();
        let factory = gtk4::SignalListItemFactory::new();
        let list = gtk4::ListView::new(Some(selection.clone()), Some(factory.clone()));
        let scrolled = gtk4::ScrolledWindow::builder()
            .child(&list)
            .vexpand(true)
            .hexpand(true)
            .build();
        let root_widget = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root_widget.append(&bar);
        root_widget.append(&scrolled);
        root_widget.append(&status);

        let panel = Self(Rc::new(Inner {
            root_widget,
            field: field.clone(),
            kinds: kinds.clone(),
            list: list.clone(),
            store,
            selection,
            status,
            backend,
            live,
            root: RefCell::new(Location::local("/")),
            running: RefCell::default(),
            turn: Cell::new(0),
            host: RefCell::new(Some(host)),
        }));
        panel.wire(&factory, &close);
        panel
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.0.root_widget
    }

    /// Starts over, searching below `root`.
    pub fn open(&self, root: Location) {
        *self.0.root.borrow_mut() = root;
        self.0.field.set_text("");
        self.0.kinds.set_selected(0);
        self.0.field.set_placeholder_text(Some(&format!(
            "{} “{}”",
            tr("Search in"),
            self.0.root.borrow().display_name()
        )));
        self.start();
        self.0.field.grab_focus();
    }

    /// Drops the running search and its results.
    pub fn stop(&self) {
        self.0.turn.set(self.0.turn.get() + 1);
        if let Some(running) = self.0.running.borrow_mut().take() {
            running.abort();
        }
        self.0.store.remove_all();
    }

    /// Takes out results that are no longer there, after an operation.
    pub fn prune(&self) {
        let panel = self.clone();
        glib::spawn_future_local(async move {
            let turn = panel.0.turn.get();
            for entry in panel.entries() {
                let gone = panel.0.backend.stat(&entry.location).await.is_err();
                if panel.0.turn.get() != turn {
                    return;
                }
                if gone && let Some(at) = panel.position_of(&entry.location) {
                    panel.0.store.remove(at);
                    let left = panel.0.store.n_items();
                    panel.0.status.set_text(&format!("{left} {}", tr("found")));
                }
            }
        });
    }

    /// Selects a result and puts the keyboard on it.
    fn go_to(&self, position: u32) {
        self.0.selection.select_item(position, true);
        self.0.list.grab_focus();
        self.0
            .list
            .scroll_to(position, gtk4::ListScrollFlags::FOCUS, None);
    }

    fn entry_at(&self, position: u32) -> Option<Entry> {
        self.0
            .store
            .item(position)
            .and_downcast::<EntryObject>()
            .map(|object| object.entry())
    }

    fn entries(&self) -> Vec<Entry> {
        (0..self.0.store.n_items())
            .filter_map(|i| self.entry_at(i))
            .collect()
    }

    fn position_of(&self, location: &Location) -> Option<u32> {
        (0..self.0.store.n_items())
            .find(|&i| self.entry_at(i).is_some_and(|e| e.location == *location))
    }

    fn start(&self) {
        self.stop();
        let text = self.0.field.text().to_string();
        if text.trim().is_empty() {
            self.0
                .status
                .set_text(&tr("Type part of a name to search for."));
            return;
        }
        let kind = KINDS
            .get(self.0.kinds.selected() as usize)
            .copied()
            .unwrap_or_default();
        let query = Query {
            text,
            kind,
            hidden: self.0.live.get().view.listing_config().show_hidden,
        };
        let root = self.0.root.borrow().clone();
        let skip = root
            .local_path()
            .map(|path| {
                let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
                search::skipped_mounts(&mounts, path)
            })
            .unwrap_or_default();
        let turn = self.0.turn.get();
        let panel = self.clone();
        self.0.status.set_text(&tr("Searching…"));
        let (walk, handle) = abortable(async move {
            let found = {
                let panel = panel.clone();
                move |batch: Vec<Entry>| {
                    let objects: Vec<EntryObject> =
                        batch.into_iter().map(EntryObject::new).collect();
                    panel.0.store.extend_from_slice(&objects);
                }
            };
            let cut = search::search(&*panel.0.backend, root, query, skip, found).await;
            // Let the pause between keystrokes pass before claiming there is nothing.
            if panel.0.turn.get() == turn {
                let count = panel.0.store.n_items();
                panel.0.status.set_text(&if cut {
                    format!("{} {count}", tr("Showing only the first"))
                } else if count == 0 {
                    tr("Nothing found.")
                } else {
                    format!("{count} {}", tr("found"))
                });
            }
        });
        *self.0.running.borrow_mut() = Some(handle);
        glib::spawn_future_local(async move {
            // A moment's grace: the next letter usually follows at once.
            glib::timeout_future(Duration::from_millis(200)).await;
            let _ = walk.await;
        });
    }

    fn with_host<R>(&self, f: impl FnOnce(&Host) -> R) -> Option<R> {
        self.0.host.borrow().as_ref().map(f)
    }

    fn close(&self) {
        let close = self.with_host(|h| h.close.clone());
        if let Some(close) = close {
            close();
        }
    }

    fn reveal(&self, entry: Entry) {
        let reveal = self.with_host(|h| h.reveal.clone());
        if let Some(reveal) = reveal {
            reveal(entry);
        }
    }

    fn act(&self, action: Action) {
        if let Some(act) = self.with_host(|h| h.act.clone()).flatten() {
            act(action);
        }
    }

    fn can_act(&self) -> bool {
        self.with_host(|h| h.act.is_some()).unwrap_or(false)
    }

    /// Enter or a double click: open a file, go into a folder. Where nothing can be opened,
    /// show it in the columns.
    fn activate(&self, entry: Entry) {
        if entry.is_dir_like() || !self.can_act() {
            self.reveal(entry);
        } else {
            self.act(Action::Open(vec![entry]));
        }
    }

    fn quick_look(&self) {
        let Some(window) = self.0.root_widget.root().and_downcast::<gtk4::Window>() else {
            return;
        };
        let open = self.with_host(|h| h.act.clone()).flatten().map(|act| {
            Rc::new(move |entries| act(Action::Open(entries))) as Rc<dyn Fn(Vec<Entry>)>
        });
        crate::quick_look::show(&window, Rc::new(self.clone()), open);
    }

    fn show_menu(&self, widget: &gtk4::Widget, position: u32, x: f64, y: f64) {
        if !self.0.selection.is_selected(position) {
            self.0.selection.select_item(position, true);
        }
        let selected = self.selection();
        let Some(first) = selected.first().cloned() else {
            return;
        };
        let mut items = Vec::new();
        let item = |label: String, run: Box<dyn Fn(&SearchPanel)>| {
            let panel = self.clone();
            menu::Item::action(label, move || run(&panel))
        };
        if self.can_act() {
            let entries = selected.clone();
            items.push(item(
                tr("Open"),
                Box::new(move |p| p.act(Action::Open(entries.clone()))),
            ));
        }
        items.push(item(tr("Quick Look"), Box::new(SearchPanel::quick_look)));
        items.push(item(
            tr("Show in Folder"),
            Box::new(move |p| p.reveal(first.clone())),
        ));
        if self.can_act() {
            let entries = selected.clone();
            items.push(item(
                tr("Copy"),
                Box::new(move |p| p.act(Action::Copy(entries.clone()))),
            ));
            items.push(item(
                tr("Move to Trash"),
                Box::new(move |p| p.act(Action::Trash(selected.clone()))),
            ));
        }
        menu::show(widget, x, y, items);
    }

    fn wire(&self, factory: &gtk4::SignalListItemFactory, close: &gtk4::Button) {
        let weak = Rc::downgrade(&self.0);
        factory.connect_setup({
            let weak = weak.clone();
            move |_, item| {
                let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                row.append(&gtk4::Image::new());
                row.append(
                    &gtk4::Label::builder()
                        .xalign(0.0)
                        .ellipsize(gtk4::pango::EllipsizeMode::Middle)
                        .build(),
                );
                row.append(
                    &gtk4::Label::builder()
                        .xalign(1.0)
                        .hexpand(true)
                        .ellipsize(gtk4::pango::EllipsizeMode::Start)
                        .css_classes(["dim-label"])
                        .build(),
                );
                let click = gtk4::GestureClick::new();
                click.set_button(gdk::BUTTON_SECONDARY);
                click.connect_pressed({
                    let (weak, item, row) = (weak.clone(), item.downgrade(), row.downgrade());
                    move |_, _, x, y| {
                        if let (Some(inner), Some(item), Some(row)) =
                            (weak.upgrade(), item.upgrade(), row.upgrade())
                        {
                            SearchPanel(inner).show_menu(row.upcast_ref(), item.position(), x, y);
                        }
                    }
                });
                row.add_controller(click);
                item.set_child(Some(&row));
            }
        });
        factory.connect_bind({
            let weak = weak.clone();
            move |_, item| {
                let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
                    return;
                };
                let (Some(inner), Some(object), Some(row)) = (
                    weak.upgrade(),
                    item.item().and_downcast::<EntryObject>(),
                    item.child().and_downcast::<gtk4::Box>(),
                ) else {
                    return;
                };
                let entry = object.entry();
                let image = row.first_child().and_downcast::<gtk4::Image>();
                let name = image
                    .as_ref()
                    .and_then(|i| i.next_sibling())
                    .and_downcast::<gtk4::Label>();
                let folder = row.last_child().and_downcast::<gtk4::Label>();
                if let (Some(image), Some(name), Some(folder)) = (image, name, folder) {
                    let icons = crate::column::icon_names(&entry);
                    let icons: Vec<&str> = icons.iter().map(String::as_str).collect();
                    image.set_from_gicon(&gio::ThemedIcon::from_names(&icons));
                    name.set_text(&entry.display_name);
                    folder.set_text(&inner.folder_of(&entry.location));
                }
            }
        });

        let panel = || Rc::downgrade(&self.0);
        self.0.field.connect_changed({
            let weak = panel();
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    SearchPanel(inner).start();
                }
            }
        });
        self.0.kinds.connect_selected_notify({
            let weak = panel();
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    SearchPanel(inner).start();
                }
            }
        });
        close.connect_clicked({
            let weak = panel();
            move |_| {
                if let Some(inner) = weak.upgrade() {
                    SearchPanel(inner).close();
                }
            }
        });
        self.0.list.connect_activate({
            let weak = panel();
            move |_, position| {
                if let Some(panel) = weak.upgrade().map(SearchPanel)
                    && let Some(entry) = panel.entry_at(position)
                {
                    panel.activate(entry);
                }
            }
        });

        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        keys.connect_key_pressed({
            let weak = panel();
            move |_, key, _, state| {
                let Some(panel) = weak.upgrade().map(SearchPanel) else {
                    return glib::Propagation::Proceed;
                };
                if key == gdk::Key::Escape {
                    panel.close();
                    return glib::Propagation::Stop;
                }
                let typing = panel
                    .0
                    .field
                    .state_flags()
                    .contains(gtk4::StateFlags::FOCUS_WITHIN);
                if typing {
                    // Down or Enter moves on to the results.
                    if matches!(key, gdk::Key::Down | gdk::Key::Return)
                        && panel.0.store.n_items() > 0
                    {
                        panel.go_to(0);
                        return glib::Propagation::Stop;
                    }
                    return glib::Propagation::Proceed;
                }
                let accel = keymap::accel_of(key, state);
                let selected = panel.selection();
                if selected.is_empty() {
                    return glib::Propagation::Proceed;
                }
                match panel.0.live.get().keys.action_for(&accel) {
                    Some(KeyAction::QuickLook) => panel.quick_look(),
                    Some(KeyAction::Copy) => panel.act(Action::Copy(selected)),
                    Some(KeyAction::Trash) => panel.act(Action::Trash(selected)),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        self.0.root_widget.add_controller(keys);
    }
}

impl Inner {
    /// The folder of a result, as seen from where the search started.
    fn folder_of(&self, location: &Location) -> String {
        let root = self.root.borrow();
        let parent = location
            .local_path()
            .and_then(|p| p.parent())
            .map(PathBuf::from);
        match (parent, root.local_path()) {
            (Some(parent), Some(root_path)) => parent
                .strip_prefix(root_path)
                .ok()
                .filter(|p| !p.as_os_str().is_empty())
                .map_or_else(|| root.display_name(), |p| p.to_string_lossy().into_owned()),
            _ => String::new(),
        }
    }
}

impl Browsed for SearchPanel {
    fn selection(&self) -> Vec<Entry> {
        (0..self.0.store.n_items())
            .filter(|&i| self.0.selection.is_selected(i))
            .filter_map(|i| self.entry_at(i))
            .collect()
    }

    fn step(&self, delta: i32) {
        let selected = self.0.selection.selection();
        if selected.is_empty() {
            return;
        }
        let last = self.0.store.n_items().saturating_sub(1);
        let at = selected.nth(0).saturating_add_signed(delta).min(last);
        self.0.selection.select_item(at, true);
    }

    fn focus_active(&self) {
        let selected = self.0.selection.selection();
        if !selected.is_empty() {
            self.0.list.grab_focus();
            self.0
                .list
                .scroll_to(selected.nth(0), gtk4::ListScrollFlags::FOCUS, None);
        }
    }
}
