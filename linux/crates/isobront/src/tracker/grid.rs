use super::{Editor, lane_ink};
use crate::theme;
use egui::{Align2, Rect, Role, Sense, Stroke, StrokeKind, Ui, WidgetInfo, pos2, vec2};
use isobront_engine::key_name;
use isobront_tracker::{Cell, LANES, Pattern};

const NUMBER: f32 = 38.0;
/// The name of a track, and below it what the track plays on.
const NAME: f32 = 28.0;
const PLAYS_ON: f32 = 19.0;
pub(super) const HEADER: f32 = NAME + PLAYS_ON + 4.0;

impl Editor {
    pub(super) fn grid(
        &mut self,
        ui: &mut Ui,
        pattern: &Pattern,
        row_height: f32,
        head: Option<usize>,
        edit: bool,
        mut plays_on: impl FnMut(&mut Ui, usize, Rect),
    ) -> Option<bool> {
        let mut write = None;
        let width = ui.available_width().max(632.0);
        let step = (width - NUMBER) / 8.0;
        let (area, _) = ui.allocate_exact_size(vec2(width, HEADER + 16.0 * row_height), Sense::hover());
        let origin = area.min;
        let paint = ui.painter_at(area);
        paint.rect_filled(area, 3, theme::WELL);
        paint.text(
            origin + vec2(NUMBER / 2.0, HEADER / 2.0),
            Align2::CENTER_CENTER,
            "ROW",
            theme::digits(11.0),
            theme::DIM,
        );
        let selected = self.lane;
        for (lane, name) in LANES.iter().enumerate() {
            let x = origin.x + NUMBER + lane as f32 * step;
            let header = Rect::from_min_size(pos2(x, origin.y), vec2(step - 2.0, NAME));
            let ink = lane_ink(lane);
            paint.rect_filled(header, 2, if lane == selected { ink } else { theme::STRIP });
            let text = format!("{:02}  {name}", lane + 1);
            paint.text(
                header.center(),
                Align2::CENTER_CENTER,
                &text,
                theme::text(13.0),
                if lane == selected { theme::ON_LIT } else { ink },
            );
            let hit = ui.interact(header, ui.scope_id().with(("lane", lane)), Sense::click());
            hit.widget_info(|| WidgetInfo::labeled(Role::Button, true, &text));
            if hit.clicked() {
                self.pick(pattern, lane, self.row);
            }
            let below = pos2(x, origin.y + NAME + 1.0);
            plays_on(ui, lane, Rect::from_min_size(below, vec2(step - 2.0, PLAYS_ON)));
        }
        for (row, cells) in pattern.steps.iter().enumerate() {
            let y = origin.y + HEADER + row as f32 * row_height;
            let line = Rect::from_min_size(pos2(origin.x, y), vec2(width, row_height - 1.0));
            let downbeat = row % 4 == 0;
            let playing = head == Some(row);
            let bg = if playing {
                theme::PLAY.linear_multiply(0.34)
            } else if downbeat {
                theme::STRIP_INPUT
            } else if row % 2 == 0 {
                theme::STRIP
            } else {
                theme::DESK
            };
            paint.rect_filled(line, 0, bg);
            let row_ink = if playing {
                theme::PLAY
            } else if downbeat {
                theme::LCD
            } else {
                theme::DIM
            };
            let label = format!("{:02}", row + 1);
            paint.text(
                pos2(origin.x + NUMBER / 2.0, line.center().y),
                Align2::CENTER_CENTER,
                label,
                theme::digits(13.0),
                row_ink,
            );
            if playing || downbeat {
                paint.rect_filled(Rect::from_min_size(line.min, vec2(3.0, line.height())), 0, row_ink);
            }
            for (lane, &cell) in cells.iter().enumerate() {
                let x = origin.x + NUMBER + step * lane as f32;
                let rect = Rect::from_min_size(pos2(x, y), vec2(step - 2.0, row_height - 1.0));
                let ink = lane_ink(lane);
                let here = (self.lane, self.row) == (lane, row);
                let id = ui.scope_id().with(("step", row, lane));
                let hit = ui.interact(rect, id, Sense::click());
                let name = format!("{} row {}", LANES[lane], row + 1);
                hit.widget_info(|| WidgetInfo::labeled(Role::Button, true, &name));
                if hit.clicked() || hit.secondary_clicked() {
                    self.pick(pattern, lane, row);
                    if edit && (hit.double_clicked() || hit.secondary_clicked()) {
                        write = Some(!hit.secondary_clicked());
                    }
                }
                if here || hit.hovered() {
                    paint.rect_filled(rect, 2, if here { theme::GLASS } else { theme::BUTTON });
                }
                if here {
                    paint.rect_stroke(rect, 2, Stroke::new(1.5, ink), StrokeKind::Inside);
                } else {
                    paint.vline(x - 1.0, rect.y_range(), Stroke::new(1.0, theme::WELL));
                }
                let (text, color) = match cell {
                    Cell::Empty => ("·  ·  ·".to_owned(), theme::FAINT),
                    Cell::Complex => ("MULTI".to_owned(), theme::MUTE),
                    Cell::Hit(s) => {
                        let pos = if lane == 3 && (60..92).contains(&s.key) {
                            format!("{}{:02}", if s.key >= 76 { "R" } else { "S" }, (s.key - 60) % 16 + 1)
                        } else {
                            key_name(s.key)
                        };
                        let mark = if s.hits > 1 {
                            format!("x{}", s.hits)
                        } else if s.delay > 0 {
                            format!("+{}", s.delay)
                        } else {
                            String::new()
                        };
                        let text = if step >= 91.0 {
                            format!("{pos:<3} {:03}{mark:>2}", s.velocity)
                        } else if mark.is_empty() {
                            format!("{pos} {:03}", s.velocity)
                        } else {
                            format!("{pos} {mark}")
                        };
                        let size = vec2((rect.width() - 8.0) * f32::from(s.velocity) / 127.0, 2.0);
                        paint.rect_filled(
                            Rect::from_min_size(rect.left_bottom() + vec2(4.0, -3.0), size),
                            0,
                            ink.linear_multiply(0.62),
                        );
                        hit.on_hover_text(format!(
                            "{name}   {}   Velocity {}   Gate {}   Delay {}   Hits {}",
                            key_name(s.key),
                            s.velocity,
                            s.gate,
                            s.delay,
                            s.hits
                        ));
                        (text, ink)
                    }
                };
                paint.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    text,
                    theme::digits(if step < 91.0 { 12.0 } else { 14.0 }),
                    color,
                );
            }
        }
        write
    }
}

impl Editor {
    /// A peak overview of the actual sample. Break chops are one sixteenth
    /// of this buffer. A right click picks the same slice backwards.
    pub(super) fn waveform(&mut self, ui: &mut Ui, kit: &isobront_tracker::Kit) -> bool {
        let (area, response) = ui.allocate_exact_size(vec2(ui.available_width(), 51.0), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Audition selected sound"));
        let ink = lane_ink(self.lane);
        let paint = ui.painter_at(area);
        paint.rect_filled(area, 3, theme::WELL);
        let slice_width = area.width() / 16.0;
        let audition = response.clicked() || response.secondary_clicked();
        if self.lane == 3 {
            if audition && let Some(pos) = response.interact_pointer_pos() {
                let slice = (((pos.x - area.left()) / slice_width).floor() as u8).min(15);
                self.brush.key = if response.secondary_clicked() { 76 } else { 60 } + slice;
            }
            if (60..92).contains(&self.brush.key) {
                let slot = (self.brush.key - 60) % 16;
                let start = area.left_top() + vec2(f32::from(slot) * slice_width, 0.0);
                paint.rect_filled(
                    Rect::from_min_size(start, vec2(slice_width, area.height())),
                    1,
                    if self.brush.key >= 76 { theme::LCD_DIM } else { theme::BUTTON_HOVER },
                );
            }
            for n in 1..16 {
                paint.vline(
                    area.left() + n as f32 * slice_width,
                    area.y_range(),
                    Stroke::new(1.0, theme::LINE),
                );
            }
            response.on_hover_text("Click a slice to hear it. Right-click to play it backwards.");
        } else {
            response.on_hover_text("Audition this sound with the current step settings.");
        }
        for (i, amp) in kit.waveform(self.lane).iter().enumerate() {
            let x = area.left() + (i as f32 + 0.5) * area.width() / 256.0;
            let dy = (amp * area.height() * 0.48).max(0.5);
            paint.vline(x, area.center().y - dy..=area.center().y + dy, Stroke::new(1.1, ink));
        }
        audition
    }
}
