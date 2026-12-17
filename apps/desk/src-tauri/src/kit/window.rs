#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(dead_code)]
pub struct Bounds {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub width: u32,
    pub height: u32,
    pub maximized: bool,
}

#[allow(dead_code)]
pub fn compute_restore(
    saved: Bounds,
    monitors: &[Rect],
    primary_work: Option<Rect>,
    minimum: (u32, u32),
) -> (Rect, bool) {
    let fallback_work = primary_work
        .or_else(|| monitors.first().copied())
        .unwrap_or(Rect {
            x: 0,
            y: 0,
            width: 1440,
            height: 900,
        });
    let candidate = Rect {
        x: saved.x.unwrap_or(0),
        y: saved.y.unwrap_or(0),
        width: saved.width,
        height: saved.height,
    };
    let rect = if saved.x.is_some() && saved.y.is_some() && intersects_any(candidate, monitors) {
        let work = best_work_area(candidate, monitors).unwrap_or(fallback_work);
        restore(candidate, work, minimum)
    } else {
        center_in_work(
            (
                candidate.width.max(minimum.0),
                candidate.height.max(minimum.1),
            ),
            fallback_work,
        )
    };
    (rect, saved.maximized)
}

pub fn restore(saved: Rect, work: Rect, minimum: (u32, u32)) -> Rect {
    let min_w = minimum.0.min(work.width);
    let min_h = minimum.1.min(work.height);
    let width = saved.width.clamp(min_w, work.width);
    let height = saved.height.clamp(min_h, work.height);
    let max_x = work.x + work.width.saturating_sub(width) as i32;
    let max_y = work.y + work.height.saturating_sub(height) as i32;
    Rect {
        x: saved.x.clamp(work.x, max_x),
        y: saved.y.clamp(work.y, max_y),
        width,
        height,
    }
}

pub fn intersection_area(a: Rect, b: Rect) -> u64 {
    let a_r = i64::from(a.x) + i64::from(a.width);
    let b_r = i64::from(b.x) + i64::from(b.width);
    let a_b = i64::from(a.y) + i64::from(a.height);
    let b_b = i64::from(b.y) + i64::from(b.height);
    let left = i64::from(a.x).max(i64::from(b.x));
    let top = i64::from(a.y).max(i64::from(b.y));
    let right = a_r.min(b_r);
    let bottom = a_b.min(b_b);
    let w = (right - left).max(0) as u64;
    let h = (bottom - top).max(0) as u64;
    w * h
}

pub fn intersects_any(saved: Rect, monitors: &[Rect]) -> bool {
    let req_w = u64::from(saved.width.min(48));
    let req_h = u64::from(saved.height.min(48));
    monitors.iter().any(|&m| {
        let left = i64::from(saved.x).max(i64::from(m.x));
        let top = i64::from(saved.y).max(i64::from(m.y));
        let right =
            (i64::from(saved.x) + i64::from(saved.width)).min(i64::from(m.x) + i64::from(m.width));
        let bottom = (i64::from(saved.y) + i64::from(saved.height))
            .min(i64::from(m.y) + i64::from(m.height));
        let w = (right - left).max(0) as u64;
        let h = (bottom - top).max(0) as u64;
        w >= req_w && h >= req_h
    })
}

pub fn best_work_area(saved: Rect, monitors: &[Rect]) -> Option<Rect> {
    monitors
        .iter()
        .copied()
        .max_by_key(|&m| intersection_area(saved, m))
}

pub fn is_valid_size(width: u32, height: u32, minimum: (u32, u32), maximum: (u32, u32)) -> bool {
    width >= minimum.0 && height >= minimum.1 && width <= maximum.0 && height <= maximum.1
}

pub fn is_default_size(width: u32, height: u32, default: (u32, u32)) -> bool {
    width.abs_diff(default.0) <= 2 && height.abs_diff(default.1) <= 2
}

pub fn center_in_work(size: (u32, u32), work: Rect) -> Rect {
    let width = size.0.min(work.width);
    let height = size.1.min(work.height);
    let x = work.x + (work.width.saturating_sub(width) / 2) as i32;
    let y = work.y + (work.height.saturating_sub(height) / 2) as i32;
    Rect {
        x,
        y,
        width,
        height,
    }
}
