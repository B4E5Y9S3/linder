// SPDX-License-Identifier: GPL-3.0-or-later
//! The header-bar button and popover that show copies, moves and deletions in progress, and
//! what failed (D-041).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::glib;
use gtk4::prelude::*;
use linder_core::transfer::TransferProgress;

use crate::i18n::tr;

/// A job shorter than this never shows the button.
const SHOW_AFTER: Duration = Duration::from_millis(400);
/// A job that finished well stays visible this long.
const LINGER: Duration = Duration::from_millis(900);

struct Job {
    id: u64,
    started: Instant,
    row: gtk4::Box,
    bar: gtk4::ProgressBar,
    status: gtk4::Label,
    state: Rc<RefCell<TransferProgress>>,
    /// Failed or finished: no longer updated by the timer.
    settled: bool,
}

struct Inner {
    button: gtk4::MenuButton,
    summary: gtk4::ProgressBar,
    list: gtk4::Box,
    jobs: RefCell<Vec<Job>>,
    ticking: Cell<bool>,
}

#[derive(Clone)]
pub struct JobsPanel(Rc<Inner>);

impl JobsPanel {
    pub fn new() -> Self {
        let summary = gtk4::ProgressBar::builder()
            .valign(gtk4::Align::Center)
            .width_request(56)
            .build();
        let icon = gtk4::Image::from_icon_name("folder-download-symbolic");
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        content.append(&icon);
        content.append(&summary);
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        list.set_margin_top(10);
        list.set_margin_bottom(10);
        list.set_margin_start(10);
        list.set_margin_end(10);
        list.set_width_request(340);
        let popover = gtk4::Popover::new();
        popover.set_child(Some(&list));
        let button = gtk4::MenuButton::builder()
            .child(&content)
            .popover(&popover)
            .visible(false)
            .tooltip_text(tr("Progress"))
            .build();
        crate::a11y::label(&button, &tr("Progress of copies, moves and deletions"));
        Self(Rc::new(Inner {
            button,
            summary,
            list,
            jobs: RefCell::new(Vec::new()),
            ticking: Cell::new(false),
        }))
    }

    pub fn button(&self) -> &gtk4::MenuButton {
        &self.0.button
    }

    /// Lists a running job. `state` is updated by the job; the panel reads it every so often.
    pub fn add(
        &self,
        id: u64,
        title: &str,
        state: Rc<RefCell<TransferProgress>>,
        on_cancel: impl Fn() + 'static,
    ) {
        let heading = gtk4::Label::builder()
            .label(title)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk4::pango::EllipsizeMode::Middle)
            .build();
        let cancel = gtk4::Button::from_icon_name("process-stop-symbolic");
        cancel.add_css_class("flat");
        cancel.set_tooltip_text(Some(&tr("Cancel")));
        crate::a11y::label(&cancel, &format!("{} {title}", tr("Cancel")));
        cancel.connect_clicked(move |_| on_cancel());
        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        top.append(&heading);
        top.append(&cancel);
        let bar = gtk4::ProgressBar::new();
        let status = gtk4::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .css_classes(["dim-label", "caption"])
            .build();
        let row = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        row.append(&top);
        row.append(&bar);
        row.append(&status);
        self.0.list.append(&row);
        self.0.jobs.borrow_mut().push(Job {
            id,
            started: Instant::now(),
            row,
            bar,
            status,
            state,
            settled: false,
        });
        self.start_timer();
        self.refresh();
    }

    /// The job finished without problems.
    pub fn done(&self, id: u64) {
        let shown_for = self.age(id);
        self.settle(id);
        let panel = self.clone();
        let wait = if shown_for > SHOW_AFTER {
            LINGER
        } else {
            Duration::ZERO
        };
        glib::timeout_add_local_once(wait, move || panel.remove(id));
    }

    /// Takes the job off the list.
    pub fn remove(&self, id: u64) {
        let mut jobs = self.0.jobs.borrow_mut();
        if let Some(position) = jobs.iter().position(|j| j.id == id) {
            let job = jobs.remove(position);
            self.0.list.remove(&job.row);
        }
        drop(jobs);
        self.refresh();
    }

    /// The job ended with problems: say what, and offer to do something about it.
    pub fn fail(
        &self,
        id: u64,
        message: &str,
        lines: &[String],
        action: Option<(String, Box<dyn Fn()>)>,
    ) {
        self.settle(id);
        let jobs = self.0.jobs.borrow();
        let Some(job) = jobs.iter().find(|j| j.id == id) else {
            return;
        };
        job.bar.set_visible(false);
        let mut text = message.to_owned();
        for line in lines.iter().take(4) {
            text.push_str(&format!("\n• {line}"));
        }
        if lines.len() > 4 {
            text.push_str(&format!("\n• … {} {}", lines.len() - 4, tr("more")));
        }
        job.status.set_label(&text);
        job.status.set_wrap(true);
        job.status.set_ellipsize(gtk4::pango::EllipsizeMode::None);
        job.status.remove_css_class("dim-label");
        // The stop button has no use any more; replace the row's buttons.
        if let Some(top) = job.row.first_child().and_downcast::<gtk4::Box>()
            && let Some(stop) = top.last_child()
        {
            top.remove(&stop);
        }
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        buttons.set_halign(gtk4::Align::End);
        let dismiss = gtk4::Button::with_label(&tr("Dismiss"));
        let panel = self.clone();
        dismiss.connect_clicked(move |_| panel.remove(id));
        buttons.append(&dismiss);
        if let Some((label, run)) = action {
            let retry = gtk4::Button::with_label(&label);
            let panel = self.clone();
            retry.connect_clicked(move |_| {
                panel.remove(id);
                run();
            });
            buttons.append(&retry);
        }
        job.row.append(&buttons);
        drop(jobs);
        self.0.button.add_css_class("error");
        self.refresh();
        self.0.button.set_visible(true);
    }

    fn settle(&self, id: u64) {
        if let Some(job) = self.0.jobs.borrow_mut().iter_mut().find(|j| j.id == id) {
            job.settled = true;
        }
    }

    fn age(&self, id: u64) -> Duration {
        self.0
            .jobs
            .borrow()
            .iter()
            .find(|j| j.id == id)
            .map_or(Duration::ZERO, |j| j.started.elapsed())
    }

    fn start_timer(&self) {
        if self.0.ticking.replace(true) {
            return;
        }
        let panel = self.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            panel.refresh();
            let running = panel.0.jobs.borrow().iter().any(|j| !j.settled);
            if !running {
                panel.0.ticking.set(false);
            }
            if running {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Redraws every running job, and the button.
    fn refresh(&self) {
        let jobs = self.0.jobs.borrow();
        let (mut sum, mut counted) = (0.0, 0);
        let mut unknown = false;
        for job in jobs.iter().filter(|j| !j.settled) {
            let progress = job.state.borrow();
            match progress.fraction() {
                Some(fraction) => {
                    job.bar.set_fraction(fraction);
                    sum += fraction;
                    counted += 1;
                }
                None => {
                    job.bar.pulse();
                    unknown = true;
                }
            }
            job.status.set_label(&describe(&progress));
        }
        if counted > 0 && !unknown {
            self.0.summary.set_fraction(sum / f64::from(counted));
        } else {
            self.0.summary.pulse();
        }
        let failed = jobs.iter().any(|j| j.settled && !j.bar.is_visible());
        let slow = jobs
            .iter()
            .any(|j| !j.settled && j.started.elapsed() > SHOW_AFTER);
        self.0.button.set_visible(
            slow || failed
                || jobs
                    .iter()
                    .any(|j| j.settled && j.started.elapsed() > SHOW_AFTER),
        );
        if !failed {
            self.0.button.remove_css_class("error");
        }
        self.0.summary.set_visible(!failed);
    }
}

/// "photo.jpg · 3 of 12 items · 20 MB of 1.2 GB".
fn describe(progress: &TransferProgress) -> String {
    if progress.scanning {
        return tr("Preparing…");
    }
    let mut parts = Vec::new();
    if !progress.current.is_empty() {
        parts.push(progress.current.clone());
    }
    if progress.items_total > 0 {
        parts.push(format!(
            "{} {} {} {}",
            progress.items_done,
            tr("of"),
            progress.items_total,
            tr("items")
        ));
    } else if progress.items_done > 0 {
        parts.push(format!("{} {}", progress.items_done, tr("items")));
    }
    if progress.bytes_total > 0 {
        parts.push(format!(
            "{} {} {}",
            glib::format_size(progress.bytes_done),
            tr("of"),
            glib::format_size(progress.bytes_total)
        ));
    }
    parts.join(" · ")
}
