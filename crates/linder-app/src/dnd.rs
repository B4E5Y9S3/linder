// SPDX-License-Identifier: GPL-3.0-or-later
//! Drag and drop: the GTK pieces shared by the columns, sidebar, path bar and tabs. What a
//! drop does is decided by [`linder_core::dnd`]; carrying it out is `file_ops`' business.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use linder_core::Location;
use linder_core::dnd::{self, Intent};
use linder_core::transfer::Mode;

use crate::i18n::tr;

/// Where files can be dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dest {
    Folder(Location),
    Trash,
}

/// Carries out a drop.
pub type Dropper = Rc<dyn Fn(Vec<Location>, Dest, Mode)>;

/// What a drop on `location` means: trash for the trash itself, a folder for local ones, and
/// nothing for other places (items inside the trash, for example).
pub fn dest_for(location: &Location) -> Option<Dest> {
    match location.scheme() {
        linder_core::Scheme::Trash => location.parent().is_none().then_some(Dest::Trash),
        linder_core::Scheme::Local => Some(Dest::Folder(location.clone())),
        _ => None,
    }
}

/// Lets `widget` be dragged. `files` says what is dragged: nothing means no drag starts.
pub fn add_source(widget: &impl IsA<gtk4::Widget>, files: impl Fn() -> Vec<Location> + 'static) {
    let source = gtk4::DragSource::builder()
        .actions(gdk::DragAction::COPY | gdk::DragAction::MOVE)
        .build();
    let dragged: Rc<RefCell<Vec<Location>>> = Rc::default();
    source.connect_prepare({
        let dragged = dragged.clone();
        move |_, _, _| {
            let locations = files();
            let handles: Vec<gio::File> = locations
                .iter()
                .filter_map(|l| l.local_path().map(gio::File::for_path))
                .collect();
            if handles.is_empty() {
                return None;
            }
            *dragged.borrow_mut() = locations;
            // GTK offers a file list to other programs as `text/uri-list` too.
            Some(gdk::ContentProvider::for_value(
                &gdk::FileList::from_array(&handles).to_value(),
            ))
        }
    });
    source.connect_drag_begin(move |source, drag| {
        // The press has become a drag. Without this the list would still take the release for a
        // click, select only this row and close the columns the files are being dragged into.
        source.set_state(gtk4::EventSequenceState::Claimed);
        let locations = dragged.borrow();
        let text = match locations.as_slice() {
            [one] => one.display_name(),
            many => format!("{} {}", many.len(), tr("items")),
        };
        let label = gtk4::Label::new(Some(&text));
        label.add_css_class("linder-drag-icon");
        if let Ok(icon) = gtk4::DragIcon::for_drag(drag).downcast::<gtk4::DragIcon>() {
            icon.set_child(Some(&label));
        }
    });
    widget.add_controller(source);
}

/// Makes `widget` accept files. `dest` says where they would go right now, or nothing if this
/// is not a place for files at the moment.
pub fn add_target(
    widget: &impl IsA<gtk4::Widget>,
    dest: impl Fn() -> Option<Dest> + 'static,
    drop: impl Fn(Vec<Location>, Dest, Mode) + 'static,
) {
    let dest = Rc::new(dest);
    let target = gtk4::DropTarget::new(
        gdk::FileList::static_type(),
        gdk::DragAction::COPY | gdk::DragAction::MOVE,
    );
    // The files are needed while hovering, to refuse drops that would do nothing.
    target.set_preload(true);
    target.connect_accept({
        let dest = dest.clone();
        move |_, offer| {
            dest().is_some() && offer.formats().contains_type(gdk::FileList::static_type())
        }
    });
    let action = {
        let dest = dest.clone();
        Rc::new(move |target: &gtk4::DropTarget| {
            let Some(dest) = dest() else {
                return gdk::DragAction::empty();
            };
            let files = target
                .value_as::<gdk::FileList>()
                .map(|list| locations(&list));
            match decide(target, &dest, files.as_deref()) {
                Some(Mode::Copy) => gdk::DragAction::COPY,
                Some(Mode::Move) => gdk::DragAction::MOVE,
                None => gdk::DragAction::empty(),
            }
        })
    };
    target.connect_enter({
        let action = action.clone();
        move |target, _, _| action(target)
    });
    target.connect_motion(move |target, _, _| action(target));
    target.connect_drop(move |target, value, _, _| {
        let (Some(dest), Ok(list)) = (dest(), value.get::<gdk::FileList>()) else {
            return false;
        };
        let files = locations(&list);
        let Some(mode) = decide(target, &dest, Some(&files)) else {
            return false;
        };
        if files.is_empty() {
            return false;
        }
        drop(files, dest.clone(), mode);
        true
    });
    widget.add_controller(target);
}

/// The local files of a dropped list.
fn locations(list: &gdk::FileList) -> Vec<Location> {
    list.files()
        .iter()
        .filter_map(|file| file.path().map(Location::local))
        .collect()
}

/// Move, copy or nothing. Before the files are known (another program is still sending
/// them) the answer assumes they are fine.
fn decide(target: &gtk4::DropTarget, dest: &Dest, files: Option<&[Location]>) -> Option<Mode> {
    let offered = target.current_drop()?.actions();
    let keys = target.current_event_state();
    let intent = Intent {
        copy_offered: offered.contains(gdk::DragAction::COPY),
        move_offered: offered.contains(gdk::DragAction::MOVE),
        ctrl: keys.contains(gdk::ModifierType::CONTROL_MASK),
        shift: keys.contains(gdk::ModifierType::SHIFT_MASK),
    };
    match dest {
        // Trashing is moving, whatever the keys say.
        Dest::Trash => intent.move_offered.then_some(Mode::Move),
        Dest::Folder(dir) => {
            let files = files.map(|files| dnd::movable(files, dir));
            let files = files.as_deref();
            let same = files.is_some_and(|files| dnd::same_device(files, dir));
            let mode = dnd::choose_mode(intent, same)?;
            match files {
                Some(files) if !dnd::is_useful(files, dir, mode) => None,
                _ => Some(mode),
            }
        }
    }
}

/// Calls `open` when a drag rests on `widget` for `delay`.
pub fn on_hover(widget: &impl IsA<gtk4::Widget>, delay: Duration, open: impl Fn() + 'static) {
    let open = Rc::new(open);
    let waiting: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();
    let cancel = {
        let waiting = waiting.clone();
        Rc::new(move || {
            if let Some(source) = waiting.borrow_mut().take() {
                source.remove();
            }
        })
    };
    let motion = gtk4::DropControllerMotion::new();
    motion.connect_enter({
        let (cancel, waiting) = (cancel.clone(), waiting.clone());
        move |_, _, _| {
            cancel();
            let (open, done) = (open.clone(), waiting.clone());
            let source = glib::timeout_add_local_once(delay, move || {
                done.borrow_mut().take();
                open();
            });
            *waiting.borrow_mut() = Some(source);
        }
    });
    motion.connect_leave(move |_| cancel());
    widget.add_controller(motion);
}

/// How close to an edge a drag makes it scroll, and by how much each tick.
const EDGE: f64 = 32.0;
const STEP: f64 = 12.0;

/// Scrolls `scrolled` along `axis` while a drag rests near one of its ends.
pub fn autoscroll(scrolled: &gtk4::ScrolledWindow, axis: gtk4::Orientation) {
    let speed = Rc::new(Cell::new(0.0_f64));
    let ticking = Rc::new(Cell::new(false));
    let motion = gtk4::DropControllerMotion::new();
    let weak = scrolled.downgrade();
    motion.connect_motion({
        let (speed, ticking, weak) = (speed.clone(), ticking.clone(), weak.clone());
        move |_, x, y| {
            let Some(scrolled) = weak.upgrade() else {
                return;
            };
            let (at, length) = match axis {
                gtk4::Orientation::Horizontal => (x, f64::from(scrolled.width())),
                _ => (y, f64::from(scrolled.height())),
            };
            speed.set(if at < EDGE {
                -STEP
            } else if at > length - EDGE {
                STEP
            } else {
                0.0
            });
            if speed.get() != 0.0 && !ticking.replace(true) {
                let (speed, ticking, weak) = (speed.clone(), ticking.clone(), weak.clone());
                glib::timeout_add_local(Duration::from_millis(30), move || {
                    let step = speed.get();
                    let Some(scrolled) = weak.upgrade().filter(|_| step != 0.0) else {
                        ticking.set(false);
                        return glib::ControlFlow::Break;
                    };
                    let adjustment = match axis {
                        gtk4::Orientation::Horizontal => scrolled.hadjustment(),
                        _ => scrolled.vadjustment(),
                    };
                    adjustment.set_value(adjustment.value() + step);
                    glib::ControlFlow::Continue
                });
            }
        }
    });
    motion.connect_leave(move |_| speed.set(0.0));
    scrolled.add_controller(motion);
}
