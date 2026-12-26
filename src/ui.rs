//! Layout, drawing and hit testing. All coordinates are in 96-DPI units.

use crate::model::{Snapshot, format_time};
use tiny_skia::*;

pub const CANVAS_W: f32 = 400.0;
pub const CANVAS_H: f32 = 204.0;
const TOP: f32 = 6.0;
const EXPANDED: (f32, f32) = (368.0, 188.0);
const IDLE: (f32, f32) = (118.0, 32.0);
const PLAYING: (f32, f32) = (224.0, 34.0);

const WHITE: [u8; 4] = [255, 255, 255, 255];
const DIM: [u8; 4] = [152, 152, 160, 255];
const TRACK_BG: [u8; 4] = [62, 62, 68, 255];
const ACCENT: [u8; 4] = [255, 92, 108, 255];

pub trait Text {
    /// Draws one line, vertically centred on `y`, cut with an ellipsis at `w`.
    /// `x`, `y`, `w` and `size` are in device pixels.
    fn draw(&mut self, target: &mut Pixmap, s: &str, x: f32, y: f32, w: f32, style: TextStyle);
}

#[derive(Clone, Copy)]
pub struct TextStyle {
    pub size: f32,
    pub bold: bool,
    pub color: [u8; 4],
    pub align: Align,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Previous,
    PlayPause,
    Next,
    /// Fraction along the progress bar.
    Seek(f32),
    Volume(f32),
    Mute,
    Output,
    Settings,
}

#[derive(Clone, Copy)]
pub struct Island {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Island {
    /// `open` runs from 0 (pill) to 1 (card).
    pub fn new(open: f32, has_track: bool) -> Self {
        let from = if has_track { PLAYING } else { IDLE };
        let w = from.0 + (EXPANDED.0 - from.0) * open;
        let h = from.1 + (EXPANDED.1 - from.1) * open;
        Island {
            x: (CANVAS_W - w) / 2.0,
            y: TOP,
            w,
            h,
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        // Includes the strip above, so pushing the mouse to the screen edge opens it.
        x >= self.x && x <= self.x + self.w && y >= 0.0 && y <= self.y + self.h
    }
}

const BAR_X: (f32, f32) = (76.0, 324.0);
const SEEK_Y: f32 = 88.0;
const VOL_Y: f32 = 147.0;
const VOL_X: (f32, f32) = (58.0, 318.0);
const CONTROLS_Y: f32 = 117.0;

fn fraction(x: f32, (a, b): (f32, f32)) -> f32 {
    ((x - a) / (b - a)).clamp(0.0, 1.0)
}

/// Position of a drag on a slider, even once the pointer has left it.
pub fn drag(hit: Hit, x: f32) -> Hit {
    match hit {
        Hit::Seek(_) => Hit::Seek(fraction(x, BAR_X)),
        Hit::Volume(_) => Hit::Volume(fraction(x, VOL_X)),
        other => other,
    }
}

/// What is under the pointer in the fully expanded card.
pub fn hit(x: f32, y: f32, snap: &Snapshot) -> Option<Hit> {
    let near = |cx: f32, cy: f32| (x - cx).abs() <= 18.0 && (y - cy).abs() <= 15.0;
    let on_bar =
        |(a, b): (f32, f32), cy: f32| x >= a - 6.0 && x <= b + 6.0 && (y - cy).abs() <= 9.0;
    if let Some(t) = &snap.track {
        if near(140.0, CONTROLS_Y) {
            return Some(Hit::Previous);
        }
        if near(200.0, CONTROLS_Y) {
            return Some(Hit::PlayPause);
        }
        if near(260.0, CONTROLS_Y) {
            return Some(Hit::Next);
        }
        if t.duration > 0.0 && on_bar(BAR_X, SEEK_Y) {
            return Some(Hit::Seek(fraction(x, BAR_X)));
        }
    }
    if snap.volume.is_some() {
        if near(36.0, VOL_Y) {
            return Some(Hit::Mute);
        }
        if on_bar(VOL_X, VOL_Y) {
            return Some(Hit::Volume(fraction(x, VOL_X)));
        }
    }
    if near(350.0, VOL_Y) {
        return Some(Hit::Output);
    }
    if near(350.0, 174.0) {
        return Some(Hit::Settings);
    }
    None
}

pub struct Frame<'a> {
    pub snap: &'a Snapshot,
    pub open: f32,
    /// Seconds since start, drives the equaliser.
    pub time: f32,
    pub clock: &'a str,
}

struct Painter<'a> {
    pm: &'a mut Pixmap,
    scale: f32,
    text: &'a mut dyn Text,
}

fn paint(c: [u8; 4], alpha: f32) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(c[0], c[1], c[2], (c[3] as f32 * alpha) as u8);
    p.anti_alias = true;
    p
}

fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0);
    let k = r * 0.4477; // control point offset for a quarter circle
    let mut p = PathBuilder::new();
    p.move_to(x + r, y);
    p.line_to(x + w - r, y);
    p.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    p.line_to(x + w, y + h - r);
    p.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    p.line_to(x + r, y + h);
    p.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    p.line_to(x, y + r);
    p.cubic_to(x, y + k, x + k, y, x + r, y);
    p.close();
    p.finish()
}

impl Painter<'_> {
    fn ts(&self) -> Transform {
        Transform::from_scale(self.scale, self.scale)
    }

    fn fill(&mut self, path: Option<Path>, c: [u8; 4], a: f32) {
        if let Some(path) = path {
            let ts = self.ts();
            self.pm
                .fill_path(&path, &paint(c, a), FillRule::Winding, ts, None);
        }
    }

    fn stroke(&mut self, path: Option<Path>, c: [u8; 4], a: f32, width: f32) {
        if let Some(path) = path {
            let stroke = Stroke {
                width,
                line_cap: LineCap::Round,
                ..Stroke::default()
            };
            let ts = self.ts();
            self.pm.stroke_path(&path, &paint(c, a), &stroke, ts, None);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, c: [u8; 4], a: f32) {
        self.fill(round_rect(x, y, w, h, r), c, a);
    }

    fn poly(&mut self, pts: &[(f32, f32)], c: [u8; 4], a: f32) {
        let mut p = PathBuilder::new();
        p.move_to(pts[0].0, pts[0].1);
        for &(x, y) in &pts[1..] {
            p.line_to(x, y);
        }
        p.close();
        self.fill(p.finish(), c, a);
    }

    #[allow(clippy::too_many_arguments)]
    fn label(
        &mut self,
        s: &str,
        x: f32,
        y: f32,
        w: f32,
        size: f32,
        bold: bool,
        c: [u8; 4],
        align: Align,
        a: f32,
    ) {
        let k = self.scale;
        let color = [c[0], c[1], c[2], (c[3] as f32 * a) as u8];
        let style = TextStyle {
            size: size * k,
            bold,
            color,
            align,
        };
        self.text.draw(self.pm, s, x * k, y * k, w * k, style);
    }

    fn art(&mut self, art: Option<&Pixmap>, x: f32, y: f32, side: f32, r: f32, a: f32) {
        let Some(path) = round_rect(x, y, side, side, r) else {
            return;
        };
        let ts = self.ts();
        match art {
            Some(img) => {
                let fit = side / img.width().min(img.height()) as f32;
                let dx = x + (side - img.width() as f32 * fit) / 2.0;
                let dy = y + (side - img.height() as f32 * fit) / 2.0;
                let shader = Pattern::new(
                    img.as_ref(),
                    SpreadMode::Pad,
                    FilterQuality::Bilinear,
                    a,
                    Transform::from_row(fit, 0.0, 0.0, fit, dx, dy),
                );
                let p = Paint {
                    shader,
                    anti_alias: true,
                    ..Paint::default()
                };
                self.pm.fill_path(&path, &p, FillRule::Winding, ts, None);
            }
            None => {
                self.fill(Some(path), TRACK_BG, a);
                // Music note.
                let u = side / 48.0;
                self.fill(
                    PathBuilder::from_circle(x + 19.0 * u, y + 32.0 * u, 5.0 * u),
                    DIM,
                    a,
                );
                self.rect(x + 21.5 * u, y + 14.0 * u, 2.5 * u, 18.0 * u, u, DIM, a);
                self.rect(x + 21.5 * u, y + 14.0 * u, 11.0 * u, 4.0 * u, u, DIM, a);
            }
        }
    }

    fn equaliser(&mut self, cx: f32, cy: f32, time: f32, playing: bool, a: f32) {
        for i in 0..5 {
            let phase = time * (6.0 + i as f32 * 1.3) + i as f32 * 1.7;
            let h = if playing {
                4.0 + 10.0 * phase.sin().abs()
            } else {
                3.0
            };
            self.rect(
                cx - 9.0 + i as f32 * 4.0,
                cy - h / 2.0,
                2.4,
                h,
                1.2,
                ACCENT,
                a,
            );
        }
    }

    fn bar(&mut self, (a0, a1): (f32, f32), y: f32, value: f32, a: f32) {
        self.rect(a0, y - 2.0, a1 - a0, 4.0, 2.0, TRACK_BG, a);
        let w = (a1 - a0) * value.clamp(0.0, 1.0);
        if w > 0.5 {
            self.rect(a0, y - 2.0, w, 4.0, 2.0, WHITE, a);
        }
    }

    fn collapsed(&mut self, f: &Frame, isl: Island, a: f32) {
        let cy = isl.y + isl.h / 2.0;
        match &f.snap.track {
            Some(t) => {
                self.art(t.art.as_deref(), isl.x + 7.0, cy - 11.0, 22.0, 6.0, a);
                self.label(
                    &t.title,
                    isl.x + 37.0,
                    cy,
                    isl.w - 74.0,
                    12.0,
                    true,
                    WHITE,
                    Align::Left,
                    a,
                );
                self.equaliser(isl.x + isl.w - 19.0, cy, f.time, t.playing, a);
            }
            None => self.label(
                f.clock,
                isl.x,
                cy,
                isl.w,
                13.0,
                true,
                WHITE,
                Align::Center,
                a,
            ),
        }
    }

    fn expanded(&mut self, f: &Frame, a: f32) {
        match &f.snap.track {
            Some(t) => {
                self.art(t.art.as_deref(), 32.0, 20.0, 48.0, 10.0, a);
                self.label(
                    &t.title,
                    92.0,
                    34.0,
                    236.0,
                    14.0,
                    true,
                    WHITE,
                    Align::Left,
                    a,
                );
                self.label(
                    &t.artist,
                    92.0,
                    54.0,
                    236.0,
                    12.5,
                    false,
                    DIM,
                    Align::Left,
                    a,
                );
                self.equaliser(352.0, 44.0, f.time, t.playing, a);

                let done = if t.duration > 0.0 {
                    (t.position / t.duration) as f32
                } else {
                    0.0
                };
                self.label(
                    &format_time(t.position),
                    32.0,
                    SEEK_Y,
                    40.0,
                    10.5,
                    false,
                    DIM,
                    Align::Left,
                    a,
                );
                if t.duration > 0.0 {
                    let left = format!("-{}", format_time(t.duration - t.position));
                    self.label(
                        &left,
                        328.0,
                        SEEK_Y,
                        40.0,
                        10.5,
                        false,
                        DIM,
                        Align::Right,
                        a,
                    );
                }
                self.bar(BAR_X, SEEK_Y, done, a);

                let y = CONTROLS_Y;
                self.poly(&[(140.0, y - 7.0), (129.0, y), (140.0, y + 7.0)], WHITE, a);
                self.poly(&[(151.0, y - 7.0), (140.0, y), (151.0, y + 7.0)], WHITE, a);
                if t.playing {
                    self.rect(193.0, y - 9.0, 5.0, 18.0, 1.5, WHITE, a);
                    self.rect(202.0, y - 9.0, 5.0, 18.0, 1.5, WHITE, a);
                } else {
                    self.poly(
                        &[(194.0, y - 10.0), (210.0, y), (194.0, y + 10.0)],
                        WHITE,
                        a,
                    );
                }
                self.poly(&[(249.0, y - 7.0), (260.0, y), (249.0, y + 7.0)], WHITE, a);
                self.poly(&[(260.0, y - 7.0), (271.0, y), (260.0, y + 7.0)], WHITE, a);
                self.label(&t.app, 32.0, 174.0, 200.0, 11.0, true, DIM, Align::Left, a);
            }
            None => {
                self.label(
                    f.clock,
                    32.0,
                    56.0,
                    336.0,
                    34.0,
                    true,
                    WHITE,
                    Align::Center,
                    a,
                );
                self.label(
                    "Nothing playing",
                    32.0,
                    96.0,
                    336.0,
                    12.5,
                    false,
                    DIM,
                    Align::Center,
                    a,
                );
            }
        }

        if let Some(v) = f.snap.volume {
            let y = VOL_Y;
            self.rect(30.0, y - 3.0, 4.0, 6.0, 0.5, DIM, a);
            self.poly(
                &[
                    (33.0, y - 3.0),
                    (39.0, y - 7.0),
                    (39.0, y + 7.0),
                    (33.0, y + 3.0),
                ],
                DIM,
                a,
            );
            if f.snap.muted {
                let mut p = PathBuilder::new();
                p.move_to(42.0, y - 3.0);
                p.line_to(48.0, y + 3.0);
                p.move_to(48.0, y - 3.0);
                p.line_to(42.0, y + 3.0);
                self.stroke(p.finish(), ACCENT, a, 1.6);
            } else {
                let mut p = PathBuilder::new();
                p.move_to(43.0, y - 4.0);
                p.quad_to(47.0, y, 43.0, y + 4.0);
                self.stroke(p.finish(), DIM, a, 1.6);
            }
            self.bar(VOL_X, y, if f.snap.muted { 0.0 } else { v }, a);
        }

        // Headphones: opens the Windows sound settings.
        let y = VOL_Y;
        let mut p = PathBuilder::new();
        p.move_to(343.0, y + 3.0);
        p.cubic_to(343.0, y - 10.0, 357.0, y - 10.0, 357.0, y + 3.0);
        self.stroke(p.finish(), DIM, a, 1.8);
        self.rect(342.0, y, 4.0, 7.0, 1.5, DIM, a);
        self.rect(354.0, y, 4.0, 7.0, 1.5, DIM, a);

        // Sliders: settings.
        for (i, knob) in [354.0, 346.0, 352.0].into_iter().enumerate() {
            let y = 169.0 + i as f32 * 5.0;
            self.rect(342.0, y - 0.8, 16.0, 1.6, 0.8, DIM, a);
            self.fill(PathBuilder::from_circle(knob, y, 2.2), DIM, a);
        }
    }
}

pub fn render(pm: &mut Pixmap, scale: f32, f: &Frame, text: &mut dyn Text) {
    pm.fill(Color::TRANSPARENT);
    let isl = Island::new(f.open, f.snap.track.is_some());
    let mut p = Painter { pm, scale, text };
    let radius = 17.0 + 13.0 * f.open.clamp(0.0, 1.0);
    p.rect(isl.x, isl.y, isl.w, isl.h, radius, [10, 10, 12, 255], 1.0);
    // Cross-fade: the pill fades out before the card fades in.
    let closed = (1.0 - f.open * 3.0).clamp(0.0, 1.0);
    let opened = ((f.open - 0.6) / 0.4).clamp(0.0, 1.0);
    if closed > 0.0 {
        p.collapsed(f, isl, closed);
    }
    if opened > 0.0 {
        p.expanded(f, opened);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Track;

    struct NoText;
    impl Text for NoText {
        fn draw(&mut self, _: &mut Pixmap, _: &str, _: f32, _: f32, _: f32, _: TextStyle) {}
    }

    fn snap() -> Snapshot {
        Snapshot {
            track: Some(Track {
                title: "t".into(),
                artist: "a".into(),
                app: "x".into(),
                playing: true,
                position: 1.0,
                duration: 10.0,
                art: None,
            }),
            volume: Some(0.5),
            muted: false,
        }
    }

    #[test]
    fn hit_targets() {
        let s = snap();
        assert_eq!(hit(200.0, CONTROLS_Y, &s), Some(Hit::PlayPause));
        assert_eq!(hit(200.0, SEEK_Y, &s), Some(Hit::Seek(0.5)));
        assert_eq!(hit(318.0, VOL_Y, &s), Some(Hit::Volume(1.0)));
        assert_eq!(hit(200.0, CONTROLS_Y, &Snapshot::default()), None);
        assert_eq!(drag(Hit::Volume(0.0), -50.0), Hit::Volume(0.0));
    }

    #[test]
    fn renders_every_stage_inside_the_canvas() {
        let mut pm = Pixmap::new(CANVAS_W as u32, CANVAS_H as u32).unwrap();
        for s in [snap(), Snapshot::default()] {
            for open in [0.0, 0.5, 1.0] {
                let f = Frame {
                    snap: &s,
                    open,
                    time: 1.0,
                    clock: "9:41",
                };
                render(&mut pm, 1.0, &f, &mut NoText);
                let isl = Island::new(open, s.track.is_some());
                assert!(isl.x >= 0.0 && isl.y + isl.h <= CANVAS_H);
                assert_eq!(pm.pixel(0, 0).unwrap().alpha(), 0);
                assert_eq!(pm.pixel(200, 10).unwrap().alpha(), 255);
            }
        }
    }
}
