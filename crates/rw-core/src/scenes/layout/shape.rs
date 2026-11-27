use super::{Bounds, Placement, n};
use serde_json::Value;

pub(super) fn opaque(layer: &Value, style: &Value) -> bool {
    let Some(fill) = layer["fill"].as_str() else {
        return false;
    };
    let color = match fill.strip_prefix('$') {
        Some(token) => style["palette"][token].as_str().unwrap_or(""),
        None => fill,
    };
    n(layer, "opacity", 1.) == 1.
        && (color.len() == 7 || color.get(7..).is_some_and(|a| a.eq_ignore_ascii_case("ff")))
}

// Skia fills closed polygons using the nonzero winding rule.
fn polygon(points: &Value, x: f64, y: f64) -> bool {
    let Some(points) = points.as_array().filter(|p| p.len() >= 3) else {
        return false;
    };
    let mut winding = 0;
    for (a, b) in points.iter().zip(points.iter().cycle().skip(1)) {
        let (ax, ay) = (a[0].as_f64().unwrap_or(0.), a[1].as_f64().unwrap_or(0.));
        let (bx, by) = (b[0].as_f64().unwrap_or(0.), b[1].as_f64().unwrap_or(0.));
        let cross = (bx - ax) * (y - ay) - (by - ay) * (x - ax);
        if ay <= y && by > y && cross > 0. {
            winding += 1;
        } else if ay > y && by <= y && cross < 0. {
            winding -= 1;
        }
    }
    winding != 0
}

fn inside(kind: &str, geometry: &Value, x: f64, y: f64) -> bool {
    if !((0. ..=1.).contains(&x) && (0. ..=1.).contains(&y)) {
        return false;
    }
    match kind {
        "rect" => true,
        "ellipse" => (2. * x - 1.).powi(2) + (2. * y - 1.).powi(2) <= 1.,
        "path" | "polygon" => polygon(&geometry["points"], x, y),
        _ => false,
    }
}

pub(super) fn hides(layer: &Value, place: &Placement, ink: Bounds) -> bool {
    let painted = |x, y| {
        let (x, y) = place.local(x, y);
        let (x, y) = (x / place.w, y / place.h);
        if !inside(layer["shape"].as_str().unwrap_or(""), layer, x, y) {
            return false;
        }
        let mask = &layer["mask"];
        let Some(kind) = mask["kind"].as_str() else {
            return true;
        };
        let (x, y) = if kind == "polygon" {
            (x, y)
        } else {
            (
                (x - n(mask, "x", 0.)) / n(mask, "width", 1.),
                (y - n(mask, "y", 0.)) / n(mask, "height", 1.),
            )
        };
        inside(kind, mask, x, y) != (mask["invert"] == true)
    };
    // A fill that covers a complete measured text run hides its letters. Check
    // the interior too, so a hole in a foreground mask can expose the title.
    [ink.left, (ink.left + ink.right) * 0.5, ink.right]
        .into_iter()
        .all(|x| {
            [ink.top, (ink.top + ink.bottom) * 0.5, ink.bottom]
                .into_iter()
                .all(|y| painted(x, y))
        })
}
