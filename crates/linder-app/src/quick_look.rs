// SPDX-License-Identifier: GPL-3.0-or-later
//! The Quick Look window (D-061): a large look at the selected file. The arrow keys move on,
//! Space or Escape close it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};
use linder_core::quicklook::{self, View};
use linder_core::{Entry, preview};

use crate::columns_view::ColumnsView;
use crate::i18n::tr;
use crate::preview_pane::PreviewPane;

/// Longest side a picture is shown at.
const IMAGE_EDGE: u32 = 4096;
/// How much of a text file is shown.
const TEXT_BYTES: usize = 256 * 1024;
/// How many pages of a PDF are drawn.
const PDF_PAGES: u32 = 20;

/// A list of files that Quick Look can be opened on and move through.
pub trait Browsed {
    fn selection(&self) -> Vec<Entry>;
    /// Selects the entry `delta` places from the selected one.
    fn step(&self, delta: i32);
    /// Gives the focus back to the list.
    fn focus_active(&self);
}

impl Browsed for ColumnsView {
    fn selection(&self) -> Vec<Entry> {
        self.selection()
    }

    fn step(&self, delta: i32) {
        self.step(delta);
    }

    fn focus_active(&self) {
        self.focus_active();
    }
}

/// What an "Open" button does with the shown file.
pub type OpenWith = Rc<dyn Fn(Vec<Entry>)>;

struct Look {
    window: gtk4::Window,
    body: gtk4::Box,
    /// The files flipped through when several were selected; empty to follow the columns.
    picked: Vec<Entry>,
    at: Cell<usize>,
    shown: RefCell<Option<Entry>>,
    /// Counts what has been shown, so that late results for an earlier file are dropped.
    turn: Cell<u64>,
}

/// Opens Quick Look on what is selected in `columns`. `open` adds an "Open" button.
pub fn show(parent: &gtk4::Window, columns: Rc<dyn Browsed>, open: Option<OpenWith>) {
    let selected = columns.selection();
    if selected.is_empty() {
        return;
    }
    let window = gtk4::Window::builder()
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .default_width(900)
        .default_height(650)
        .build();
    let header = gtk4::HeaderBar::new();
    window.set_titlebar(Some(&header));
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    window.set_child(Some(&body));
    let look = Rc::new(Look {
        window: window.clone(),
        body,
        picked: if selected.len() > 1 {
            selected.clone()
        } else {
            Vec::new()
        },
        at: Cell::new(0),
        shown: RefCell::new(None),
        turn: Cell::new(0),
    });
    if let Some(open) = open {
        let button = gtk4::Button::with_label(&tr("Open"));
        button.connect_clicked({
            let look = Rc::downgrade(&look);
            move |_| {
                let Some(look) = look.upgrade() else { return };
                let entry = look.shown.borrow().clone();
                look.window.close();
                if let Some(entry) = entry {
                    open(vec![entry]);
                }
            }
        });
        header.pack_end(&button);
    }

    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    keys.connect_key_pressed({
        let (look, columns) = (look.clone(), columns.clone());
        move |_, key, _, _| {
            let delta = match key {
                gdk::Key::Escape | gdk::Key::space => {
                    look.window.close();
                    return glib::Propagation::Stop;
                }
                gdk::Key::Up | gdk::Key::Left => -1,
                gdk::Key::Down | gdk::Key::Right => 1,
                _ => return glib::Propagation::Proceed,
            };
            if !look.picked.is_empty() {
                let count = i32::try_from(look.picked.len()).unwrap_or(i32::MAX);
                let at = i32::try_from(look.at.get()).unwrap_or(0);
                look.at.set((at + delta).rem_euclid(count) as usize);
                look.show(look.picked[look.at.get()].clone());
            } else {
                columns.step(delta);
                if let Some(entry) = columns.selection().into_iter().next() {
                    look.show(entry);
                }
            }
            glib::Propagation::Stop
        }
    });
    window.add_controller(keys);
    window.connect_close_request({
        let (look, columns) = (look.clone(), columns.clone());
        move |_| {
            // Stops whatever is playing.
            look.turn.set(look.turn.get() + 1);
            look.clear();
            columns.focus_active();
            glib::Propagation::Proceed
        }
    });

    look.show(selected[0].clone());
    window.present();
}

impl Look {
    fn clear(&self) {
        while let Some(child) = self.body.first_child() {
            if let Some(video) = child.downcast_ref::<gtk4::Video>() {
                if let Some(stream) = video.media_stream() {
                    stream.pause();
                }
                video.set_media_stream(None::<&gtk4::MediaStream>);
            }
            self.body.remove(&child);
        }
    }

    fn fill(&self, widget: &impl IsA<gtk4::Widget>) {
        self.clear();
        widget.set_vexpand(true);
        widget.set_hexpand(true);
        self.body.append(widget);
        crate::motion::fade_in(widget);
    }

    /// The icon and facts, for what cannot be shown.
    fn details(&self, entry: &Entry, why: Option<String>) {
        let pane = PreviewPane::new();
        pane.show(entry);
        self.fill(pane.widget());
        if let Some(why) = why {
            let note = gtk4::Label::builder()
                .label(why)
                .css_classes(["dim-label"])
                .margin_bottom(12)
                .wrap(true)
                .build();
            self.body.append(&note);
        }
    }

    fn scrolled(&self, child: &impl IsA<gtk4::Widget>) {
        let scrolled = gtk4::ScrolledWindow::builder().child(child).build();
        self.fill(&scrolled);
    }

    fn show(self: &Rc<Self>, entry: Entry) {
        self.window.set_title(Some(&entry.display_name));
        *self.shown.borrow_mut() = Some(entry.clone());
        let turn = self.turn.get() + 1;
        self.turn.set(turn);
        let Some(path) = entry.location.local_path().map(PathBuf::from) else {
            self.details(&entry, None);
            return;
        };
        match quicklook::view_of(&entry) {
            View::Details => self.details(&entry, None),
            View::Media => self.media(entry, path),
            View::Image => self.image(entry, path),
            View::Text => self.text(entry, path),
            View::Pdf => self.pdf(entry, path),
        }
    }

    fn media(self: &Rc<Self>, entry: Entry, path: PathBuf) {
        let video = gtk4::Video::for_filename(Some(&path));
        video.set_autoplay(true);
        self.fill(&video);
        if let Some(stream) = video.media_stream() {
            let look = Rc::downgrade(self);
            let turn = self.turn.get();
            stream.connect_error_notify(move |stream| {
                if let Some(look) = look.upgrade()
                    && look.turn.get() == turn
                    && let Some(error) = stream.error()
                {
                    tracing::info!(%error, "a file could not be played");
                    let why = tr("This could not be played. A GStreamer plugin may be missing.");
                    look.details(&entry, Some(why));
                }
            });
        }
    }

    fn image(self: &Rc<Self>, entry: Entry, path: PathBuf) {
        self.clear();
        let (look, turn) = (self.clone(), self.turn.get());
        glib::spawn_future_local(async move {
            let picture = gio::spawn_blocking(move || preview::full_image(&path, IMAGE_EDGE))
                .await
                .ok()
                .flatten();
            if look.turn.get() != turn {
                return;
            }
            let Some(picture) = picture else {
                look.details(&entry, None);
                return;
            };
            let (Ok(width), Ok(height)) =
                (i32::try_from(picture.width), i32::try_from(picture.height))
            else {
                return;
            };
            let texture = gdk::MemoryTexture::new(
                width,
                height,
                gdk::MemoryFormat::R8g8b8a8,
                &glib::Bytes::from_owned(picture.rgba),
                picture.width as usize * 4,
            );
            let shown = gtk4::Picture::for_paintable(&texture);
            shown.set_content_fit(gtk4::ContentFit::ScaleDown);
            crate::a11y::label(&shown, &entry.display_name);
            look.fill(&shown);
        });
    }

    fn text(self: &Rc<Self>, entry: Entry, path: PathBuf) {
        self.clear();
        let (look, turn) = (self.clone(), self.turn.get());
        glib::spawn_future_local(async move {
            let text = gio::spawn_blocking(move || quicklook::read_text(&path, TEXT_BYTES))
                .await
                .ok()
                .flatten();
            if look.turn.get() != turn {
                return;
            }
            let Some((mut text, more)) = text else {
                look.details(&entry, None);
                return;
            };
            if more {
                text.push_str("\n…");
            }
            let shown = gtk4::TextView::builder()
                .editable(false)
                .cursor_visible(false)
                .monospace(true)
                .left_margin(12)
                .right_margin(12)
                .top_margin(8)
                .bottom_margin(8)
                .build();
            shown.buffer().set_text(&text);
            look.scrolled(&shown);
        });
    }

    /// Draws pages one after another with `pdftoppm` (from poppler), if it is installed.
    fn pdf(self: &Rc<Self>, entry: Entry, path: PathBuf) {
        self.clear();
        let pages = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        pages.set_margin_top(12);
        pages.set_margin_bottom(12);
        let (look, turn) = (self.clone(), self.turn.get());
        glib::spawn_future_local(async move {
            for page in 1..=PDF_PAGES {
                let drawn = draw_page(&path, page).await;
                if look.turn.get() != turn {
                    return;
                }
                let texture = match drawn {
                    Ok(png) => gdk::Texture::from_bytes(&png).ok(),
                    Err(missing) if missing && page == 1 => {
                        let why = tr("Install poppler to see PDF pages here.");
                        look.details(&entry, Some(why));
                        return;
                    }
                    Err(_) => None,
                };
                let Some(texture) = texture else {
                    if page == 1 {
                        look.details(&entry, None);
                    }
                    return;
                };
                let shown = gtk4::Picture::for_paintable(&texture);
                shown.set_content_fit(gtk4::ContentFit::ScaleDown);
                shown.set_can_shrink(true);
                pages.append(&shown);
                if page == 1 {
                    look.scrolled(&pages);
                }
            }
        });
    }
}

/// One page as PNG. `Err(true)` if the program is not there.
async fn draw_page(path: &std::path::Path, page: u32) -> Result<glib::Bytes, bool> {
    let page = page.to_string();
    let args = [
        "pdftoppm".as_ref(),
        "-png".as_ref(),
        "-scale-to".as_ref(),
        "1100".as_ref(),
        "-f".as_ref(),
        page.as_ref(),
        "-l".as_ref(),
        page.as_ref(),
        path.as_os_str(),
    ];
    let program = gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .map_err(|_| true)?;
    let (png, _) = program.communicate_future(None).await.map_err(|_| false)?;
    png.filter(|p| !p.is_empty() && program.is_successful())
        .ok_or(false)
}
