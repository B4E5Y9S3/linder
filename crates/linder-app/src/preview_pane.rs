// SPDX-License-Identifier: GPL-3.0-or-later
//! The preview column: shows what is selected when it is not a folder (a large icon or a
//! picture, its name and kind, and a short list of facts).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use futures::future::{AbortHandle, abortable};
use gtk4::prelude::*;
use gtk4::{gdk, glib};
use linder_core::{
    Entry, EntryKind, Metadata, PreviewContext, PreviewImage, PreviewRegistry, PreviewSkip,
    ThumbCache, mime,
};

use crate::i18n::tr;
use crate::pool::ThreadPool;

/// Narrowest the pane gets, in pixels. It grows to fill whatever width the columns leave free,
/// like the preview column in the Finder.
const MIN_WIDTH: i32 = 300;
/// Least height reserved for the picture or icon (a tall picture makes the area taller).
const VISUAL_HEIGHT: i32 = 140;
/// Worker threads decoding previews.
const DECODE_THREADS: usize = 2;

struct Inner {
    root: gtk4::ScrolledWindow,
    icon: gtk4::Image,
    picture: gtk4::Picture,
    picture_slot: gtk4::Fixed,
    name: gtk4::Label,
    kind: gtk4::Label,
    note: gtk4::Label,
    facts: gtk4::Grid,
    registry: PreviewRegistry,
    context: PreviewContext,
    /// What is currently shown, to avoid redoing the work for an unchanged selection.
    shown: RefCell<Option<Entry>>,
    loading: RefCell<Option<AbortHandle>>,
}

/// The preview pane widget. Cloning gives another handle to the same pane.
#[derive(Clone)]
pub struct PreviewPane {
    inner: Rc<Inner>,
}

impl PreviewPane {
    /// Creates an empty pane with its own decoding workers and the shared thumbnail cache.
    pub fn new() -> Self {
        let icon = gtk4::Image::builder()
            .pixel_size(96)
            .valign(gtk4::Align::Center)
            .build();
        // The picture is a 256 px thumbnail and must never be stretched to fill a wide pane. A
        // `Picture` sized by its parent would grow with the available width, so it sits in a
        // `Fixed`, which always asks for the child's own size; the `Fixed` is centered.
        // `can_shrink` defaults to true; a `Fixed` allocates a child its *minimum* size, which would
        // then be zero.
        let picture = gtk4::Picture::builder().can_shrink(false).build();
        let picture_slot = gtk4::Fixed::builder()
            .halign(gtk4::Align::Center)
            .valign(gtk4::Align::Start)
            .visible(false)
            .build();
        picture_slot.put(&picture, 0.0, 0.0);
        let visual = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        visual.set_height_request(VISUAL_HEIGHT);
        visual.set_valign(gtk4::Align::Start);
        visual.append(&icon);
        visual.append(&picture_slot);

        let name = gtk4::Label::builder()
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .justify(gtk4::Justification::Center)
            .selectable(true)
            .css_classes(["title-3"])
            .build();
        let kind = gtk4::Label::builder().css_classes(["dim-label"]).build();
        let note = gtk4::Label::builder()
            .css_classes(["dim-label"])
            .visible(false)
            .wrap(true)
            .build();
        let facts = gtk4::Grid::builder()
            .column_spacing(12)
            .row_spacing(6)
            .halign(gtk4::Align::Center)
            .margin_top(8)
            .build();

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.set_margin_top(16);
        content.set_margin_bottom(16);
        content.set_margin_start(16);
        content.set_margin_end(16);
        content.append(&visual);
        content.append(&name);
        content.append(&kind);
        content.append(&note);
        content.append(&facts);

        let root = gtk4::ScrolledWindow::builder()
            .child(&content)
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .width_request(MIN_WIDTH)
            .hexpand(true)
            .css_classes(["linder-preview"])
            .build();

        let context = PreviewContext {
            pool: Rc::new(ThreadPool::new(DECODE_THREADS)),
            cache: Arc::new(ThumbCache::system()),
        };
        Self {
            inner: Rc::new(Inner {
                root,
                icon,
                picture,
                picture_slot,
                name,
                kind,
                note,
                facts,
                registry: PreviewRegistry::standard(),
                context,
                shown: RefCell::new(None),
                loading: RefCell::new(None),
            }),
        }
    }

    /// The widget to put into the columns container.
    pub fn widget(&self) -> &gtk4::ScrolledWindow {
        &self.inner.root
    }

    /// Stops any preview that is being loaded and forgets what was shown.
    pub fn clear(&self) {
        self.inner.cancel_loading();
        self.inner.shown.borrow_mut().take();
    }

    /// Shows that several items are selected, and how much the files among them add up to.
    pub fn show_summary(&self, count: usize, bytes: u64) {
        let inner = &self.inner;
        inner.cancel_loading();
        inner.shown.borrow_mut().take();
        inner.picture_slot.set_visible(false);
        inner.picture.set_paintable(gdk::Paintable::NONE);
        inner.icon.set_visible(true);
        inner.icon.set_icon_name(Some("view-list-symbolic"));
        inner.note.set_visible(false);
        inner.name.set_text(&format!("{count} {}", tr("items")));
        inner.kind.set_text(&tr("Selected"));
        while let Some(row) = inner.facts.first_child() {
            inner.facts.remove(&row);
        }
        if bytes > 0 {
            inner.add_fact(0, &tr("Size"), glib::format_size(bytes).as_ref());
        }
    }

    /// Shows `entry`: its facts right away, and its picture as soon as it has been decoded.
    pub fn show(&self, entry: &Entry) {
        let inner = &self.inner;
        if inner.shown.borrow().as_ref() == Some(entry) {
            return;
        }
        inner.cancel_loading();
        *inner.shown.borrow_mut() = Some(entry.clone());

        let metadata = Metadata::from_entry(entry);
        inner.show_metadata(&metadata);
        crate::motion::fade_in(self.widget());

        let Some(future) = inner.registry.load(entry, &inner.context) else {
            return;
        };
        let (task, abort) = abortable(future);
        *inner.loading.borrow_mut() = Some(abort);
        let weak = Rc::downgrade(inner);
        glib::spawn_future_local(async move {
            let Ok(result) = task.await else { return };
            if let Some(inner) = weak.upgrade() {
                inner.show_result(result);
            }
        });
    }
}

impl Inner {
    fn cancel_loading(&self) {
        if let Some(abort) = self.loading.borrow_mut().take() {
            abort.abort();
        }
    }

    fn show_metadata(&self, metadata: &Metadata) {
        self.picture_slot.set_visible(false);
        self.picture.set_paintable(gdk::Paintable::NONE);
        self.icon.set_visible(true);
        self.icon
            .set_from_gicon(&crate::icons::themed(&metadata.icon_names));
        self.note.set_visible(false);
        self.name.set_text(&metadata.name);
        self.kind.set_text(&kind_line(metadata));

        while let Some(row) = self.facts.first_child() {
            self.facts.remove(&row);
        }
        let mut rows: Vec<(String, String)> = Vec::new();
        if let Some(size) = metadata.size {
            rows.push((tr("Size"), glib::format_size(size).to_string()));
        }
        if let Some(modified) = metadata.modified
            && let Some(text) = format_time(modified)
        {
            rows.push((tr("Modified"), text));
        }
        if let Some(target) = &metadata.link_target {
            rows.push((tr("Links to"), target.display().to_string()));
        }
        rows.push((tr("Where"), metadata.location.clone()));
        for (index, (label, value)) in rows.into_iter().enumerate() {
            self.add_fact(index as i32, &label, &value);
        }
    }

    fn add_fact(&self, row: i32, label: &str, value: &str) {
        let label = gtk4::Label::builder()
            .label(label)
            .xalign(1.0)
            .yalign(0.0)
            .css_classes(["dim-label"])
            .build();
        let value = gtk4::Label::builder()
            .label(value)
            .xalign(0.0)
            .yalign(0.0)
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .max_width_chars(28)
            .selectable(true)
            .build();
        self.facts.attach(&label, 0, row, 1, 1);
        self.facts.attach(&value, 1, row, 1, 1);
    }

    fn show_result(&self, result: Result<PreviewImage, PreviewSkip>) {
        match result {
            Ok(image) => {
                let bytes = glib::Bytes::from_owned(image.rgba);
                let texture = gdk::MemoryTexture::new(
                    image.width as i32,
                    image.height as i32,
                    gdk::MemoryFormat::R8g8b8a8,
                    &bytes,
                    image.width as usize * 4,
                );
                self.picture.set_paintable(Some(&texture));
                self.picture_slot.set_visible(true);
                self.icon.set_visible(false);
                if let Some((width, height)) = image.source_size {
                    let row = self.facts.last_child().map_or(0, |_| self.fact_rows());
                    self.add_fact(
                        row,
                        &tr("Dimensions"),
                        &format!("{width} \u{00D7} {height}"),
                    );
                }
            }
            Err(PreviewSkip::TooLarge) => {
                self.note.set_text(&tr("Too large to preview."));
                self.note.set_visible(true);
            }
            Err(PreviewSkip::Failed) => {}
        }
    }

    /// How many rows the facts grid has.
    fn fact_rows(&self) -> i32 {
        let mut rows = 0;
        let mut child = self.facts.first_child();
        while let Some(widget) = child {
            rows = rows.max(self.facts.query_child(&widget).1 + 1);
            child = widget.next_sibling();
        }
        rows
    }
}

/// "PNG image" or, when the system has no description, a plain word for what kind of thing it is.
fn kind_line(metadata: &Metadata) -> String {
    let described = metadata
        .content_type
        .as_deref()
        .and_then(mime::description)
        .filter(|description| !description.is_empty());
    match (&metadata.kind, described) {
        (EntryKind::Symlink(link), _) if link.broken => tr("Broken link"),
        (EntryKind::Symlink(_), Some(description)) => {
            format!("{} \u{2013} {}", tr("Link"), description)
        }
        (EntryKind::Symlink(_), None) => tr("Link"),
        (_, Some(description)) => description,
        (EntryKind::Special, None) => tr("Special file"),
        _ => tr("File"),
    }
}

/// A modification time as local, locale-formatted text.
pub(crate) fn format_time(time: std::time::SystemTime) -> Option<String> {
    let seconds = time.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    let date = glib::DateTime::from_unix_local(i64::try_from(seconds).ok()?).ok()?;
    date.format("%x %X").ok().map(|text| text.to_string())
}
