// SPDX-License-Identifier: GPL-3.0-or-later
//! Hour grid of the day and week views: one column per day, with the events placed by time.
//! What to show is decided by `calendar_view.rs`.

use crate::calendar_layout::{Block, DAY_MINUTES};
use adw::prelude::*;
use chrono::{Duration, Local, NaiveDate, NaiveTime, Timelike};
use gtk::subclass::prelude::*;
use gtk::{gdk, glib, graphene, gsk};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::BTreeSet;

/// Least height of an hour; it grows with the font.
const HOUR_HEIGHT: i32 = 48;
/// Space between the blocks and the edges of their column.
const GAP: i32 = 2;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TimeGrid {
        pub first: Cell<NaiveDate>,
        pub days: Cell<usize>,
        pub blocks: RefCell<Vec<(gtk::Widget, Block)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TimeGrid {
        const NAME: &'static str = "RustlookTimeGrid";
        type Type = super::TimeGrid;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for TimeGrid {
        fn dispose(&self) {
            self.obj().clear();
        }
    }

    impl WidgetImpl for TimeGrid {
        fn measure(&self, orientation: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            if orientation == gtk::Orientation::Vertical {
                let height = self.obj().hour_height() * 24;
                (height, height, -1, -1)
            } else {
                let width = self.obj().gutter() + self.days.get() as i32 * 24;
                (width, width, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, _: i32, _: i32) {
            let grid = self.obj();
            let hour = grid.hour_height();
            for (child, b) in self.blocks.borrow().iter() {
                let (left, day_width) = grid.column(width, b.day);
                let step = (day_width - 2.0 * GAP as f32) / b.columns as f32;
                let x = left + GAP as f32 + step * b.column as f32;
                let y = b.start as i32 * hour / 60;
                let (min_width, ..) = child.measure(gtk::Orientation::Horizontal, -1);
                let w = (step as i32 - 1).max(min_width);
                let (min_height, ..) = child.measure(gtk::Orientation::Vertical, w);
                let h = ((b.end - b.start) as i32 * hour / 60 - 1).max(min_height);
                child.size_allocate(&gtk::Allocation::new(x as i32, y, w, h), -1);
            }
        }

        fn snapshot(&self, snapshot: &gtk::Snapshot) {
            let grid = self.obj();
            let (width, height) = (grid.width() as f32, grid.height() as f32);
            let (gutter, hour) = (grid.gutter() as f32, grid.hour_height() as f32);
            let ink = |alpha: f32| {
                let mut color = grid.color();
                color.set_alpha(color.alpha() * alpha);
                color
            };
            let fill = |color: gdk::RGBA, x: f32, y: f32, w: f32, h: f32| {
                snapshot.append_color(&color, &graphene::Rect::new(x, y, w, h));
            };
            let now = Local::now().naive_local();
            let today = (now.date() - self.first.get()).num_days();
            let today = usize::try_from(today).ok().filter(|d| *d < self.days.get());
            if let Some(day) = today.filter(|_| self.days.get() > 1) {
                let (x, w) = grid.column(grid.width(), day);
                fill(ink(0.04), x, 0.0, w, height);
            }
            for h in 0..24 {
                let y = h as f32 * hour;
                if h > 0 {
                    fill(ink(0.15), gutter, y, width - gutter, 1.0);
                    let text = grid.create_pango_layout(Some(&format!("{h:02}:00")));
                    let (w, th) = text.pixel_size();
                    snapshot.save();
                    snapshot.translate(&graphene::Point::new(
                        gutter - 8.0 - w as f32,
                        y - th as f32 / 2.0,
                    ));
                    snapshot.append_layout(&text, &ink(0.6));
                    snapshot.restore();
                }
                fill(ink(0.06), gutter, y + (hour / 2.0).round(), width - gutter, 1.0);
            }
            for day in 0..self.days.get() {
                fill(ink(0.15), grid.column(grid.width(), day).0.round(), 0.0, 1.0, height);
            }
            self.parent_snapshot(snapshot);
            // Current time, over the events.
            if let Some(day) = today {
                let (x, w) = grid.column(grid.width(), day);
                let y = ((now.hour() * 60 + now.minute()) as f32 * hour / 60.0).round();
                let red = gdk::RGBA::new(0.88, 0.11, 0.14, 1.0);
                fill(red, x, y - 1.0, w, 2.0);
                let dot = graphene::Rect::new(x - 4.0, y - 4.0, 8.0, 8.0);
                snapshot.push_rounded_clip(&gsk::RoundedRect::from_rect(dot, 4.0));
                snapshot.append_color(&red, &dot);
                snapshot.pop();
            }
        }
    }
}

glib::wrapper! {
    pub struct TimeGrid(ObjectSubclass<imp::TimeGrid>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl TimeGrid {
    /// `create` is called with the day and time (in half hours) of a double click on a gap.
    pub fn new(create: impl Fn(&Self, NaiveDate, NaiveTime) + 'static) -> Self {
        let grid: Self = glib::Object::new();
        grid.set_css_classes(&["caption"]);
        let click = gtk::GestureClick::new();
        let weak = grid.downgrade();
        click.connect_pressed(move |_, presses, x, y| {
            let Some(grid) = weak.upgrade() else { return };
            let on_gap =
                grid.pick(x, y, gtk::PickFlags::DEFAULT).as_ref() == Some(grid.upcast_ref());
            if presses == 2
                && on_gap
                && let Some((day, time)) = grid.moment(x, y)
            {
                create(&grid, day, time);
            }
        });
        grid.add_controller(click);
        // Moves the line of the current time.
        let weak = grid.downgrade();
        glib::timeout_add_seconds_local(30, move || match weak.upgrade() {
            Some(grid) => {
                grid.queue_draw();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        grid
    }

    /// Replaces what is shown: `days` columns starting on `first`.
    pub fn set_content(&self, first: NaiveDate, days: usize, blocks: Vec<(gtk::Widget, Block)>) {
        self.clear();
        for (child, _) in &blocks {
            child.set_parent(self);
        }
        self.imp().first.set(first);
        self.imp().days.set(days);
        self.imp().blocks.replace(blocks);
        self.queue_resize();
    }

    fn clear(&self) {
        for (child, _) in self.imp().blocks.take() {
            child.unparent();
        }
    }

    /// Width of the column with the hours.
    pub fn gutter(&self) -> i32 {
        self.create_pango_layout(Some("00:00")).pixel_size().0 + 16
    }

    /// Two half-hour events in a row must have room for their title.
    pub fn hour_height(&self) -> i32 {
        HOUR_HEIGHT.max(2 * (self.create_pango_layout(Some("X")).pixel_size().1 + 8))
    }

    /// Left edge and width of a day.
    fn column(&self, width: i32, day: usize) -> (f32, f32) {
        let gutter = self.gutter() as f32;
        let w = (width as f32 - gutter) / self.imp().days.get().max(1) as f32;
        (gutter + w * day as f32, w)
    }

    /// Day and half hour at a point.
    fn moment(&self, x: f64, y: f64) -> Option<(NaiveDate, NaiveTime)> {
        let (left, w) = self.column(self.width(), 0);
        let day = ((x as f32 - left) / w).floor() as i64;
        if day < 0 || day >= self.imp().days.get() as i64 {
            return None;
        }
        let minutes = (y * 60.0 / f64::from(self.hour_height())) as u32 / 30 * 30;
        let time =
            NaiveTime::from_num_seconds_from_midnight_opt(minutes.min(DAY_MINUTES - 30) * 60, 0)?;
        Some((self.imp().first.get() + Duration::days(day), time))
    }
}

/// CSS class that paints an event with the colour of its calendar (`#rrggbb`).
pub fn color_class(color: Option<&str>) -> Option<String> {
    let hex = color?.trim().strip_prefix('#')?;
    let valid = hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit());
    valid.then(|| format!("calendar-{}", hex.to_ascii_lowercase()))
}

fn css(classes: &BTreeSet<String>) -> String {
    let mut css = String::from(
        "button.calendar-event { min-height: 0; min-width: 0; padding: 1px 4px; \
           border-radius: 5px; border-left: 3px solid @accent_bg_color; font-weight: normal; \
           background: mix(@window_bg_color, @accent_bg_color, 0.25); }\n\
         button.calendar-event:hover { filter: brightness(0.94); }\n",
    );
    for class in classes {
        let color = class.trim_start_matches("calendar-");
        css.push_str(&format!(
            "button.calendar-event.{class} {{ border-left-color: #{color}; \
               background: mix(@window_bg_color, #{color}, 0.25); }}\n"
        ));
    }
    css
}

/// Loads the style of the events for these calendar colours.
pub fn install_css(classes: BTreeSet<String>) {
    thread_local! {
        static PROVIDER: OnceCell<gtk::CssProvider> = const { OnceCell::new() };
        static CURRENT: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
    }
    if CURRENT.with(|c| c.borrow().as_ref() == Some(&classes)) {
        return;
    }
    PROVIDER.with(|p| {
        let provider = p.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            if let Some(display) = gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
            }
            provider
        });
        provider.load_from_string(&css(&classes));
    });
    CURRENT.with(|c| c.replace(Some(classes)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_valid_colours_reach_the_css() {
        assert_eq!(color_class(Some("#E66100")).as_deref(), Some("calendar-e66100"));
        assert_eq!(color_class(None), None);
        assert_eq!(color_class(Some("red")), None);
        assert_eq!(color_class(Some("#fff")), None);
        assert_eq!(color_class(Some("#12345;")), None);
        let css = css(&BTreeSet::from(["calendar-e66100".to_string()]));
        assert!(css.contains(".calendar-e66100 { border-left-color: #e66100;"));
    }
}
