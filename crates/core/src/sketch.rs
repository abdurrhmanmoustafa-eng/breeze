//! Drawing lines to shapes in desktop pixels.

use freefall_lines::commands::Command;
use freefall_lines::draw::base_verb;
use serde_json::{Map, Value, json};

use crate::body::Look;

/// The shape the overlay draws: `shape` names it, positions are physical
/// pixels of the desktop.
pub fn shape(c: &Command, look: &Look) -> Option<Value> {
    let verb = match c.verb.as_str() {
        "point_at" | "el_point" => "point",
        v => base_verb(v),
    };
    let num = |k: &str| c.args.get(k).and_then(Value::as_f64);
    let scale = look.scale();
    let [rx, ry, _, rh] = look.shot.region;
    let sy = rh / look.shot.height as f64;
    let at = |x: f64, y: f64| (rx + x * scale, ry + y * sy);
    let mut out = Map::new();
    let mut put = |k: &str, v: f64| {
        out.insert(k.into(), json!((v * 10.0).round() / 10.0));
    };
    if let Some(e) = c.args.get("element").filter(|e| e.is_object()) {
        // Drawn on a control: around it, or beside it.
        let g = |k: &str| e.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let (x, y) = at(g("x"), g("y"));
        let (w, h) = (g("w") * scale, g("h") * sy);
        match verb {
            "box" | "highlight" => {
                put("x", x - 5.0);
                put("y", y - 5.0);
                put("w", w + 10.0);
                put("h", h + 10.0);
            }
            "circle" | "ellipse" => {
                put("x", x - w * 0.12 - 8.0);
                put("y", y - h * 0.18 - 8.0);
                put("w", w * 1.24 + 16.0);
                put("h", h * 1.36 + 16.0);
            }
            "arrow" => {
                // From open space towards the control's near edge.
                let left = x > rx + 190.0;
                let up = y > ry + 130.0;
                let tip = (x + if left { -4.0 } else { w + 4.0 }, y + h / 2.0);
                put("x1", tip.0 + if left { -140.0 } else { 140.0 });
                put("y1", tip.1 + if up { -90.0 } else { 90.0 });
                put("x2", tip.0);
                put("y2", tip.1);
            }
            "step" => {
                put("x", x - 4.0);
                put("y", y - 4.0);
            }
            "label" | "card" | "answer" => {
                put("x", x);
                put("y", y + h + 8.0);
            }
            _ => {
                put("x", x + w / 2.0);
                put("y", y + h / 2.0);
            }
        }
    } else {
        for (kx, ky) in [("x", "y"), ("x1", "y1"), ("x2", "y2")] {
            if let (Some(x), Some(y)) = (num(kx), num(ky)) {
                let (x, y) = at(x, y);
                put(kx, x);
                put(ky, y);
            }
        }
        for k in ["w", "r"] {
            if let Some(v) = num(k) {
                put(k, v * scale);
            }
        }
        if let Some(h) = num("h") {
            put("h", h * sy);
        }
        let pair = |v: &Value| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?));
        let mut pts: Vec<(f64, f64)> = vec![];
        if let Some(list) = c.args.get("pts").and_then(Value::as_array) {
            pts = list.iter().filter_map(pair).collect();
        } else if let Some(list) = c.args.get("moves").and_then(Value::as_array) {
            let (mut x, mut y) = (num("x")?, num("y")?);
            pts.push((x, y));
            for (dx, dy) in list.iter().filter_map(pair) {
                (x, y) = (x + dx, y + dy);
                pts.push((x, y));
            }
        }
        if !pts.is_empty() {
            let pts: Vec<Value> = pts
                .into_iter()
                .map(|(x, y)| at(x, y))
                .map(|(x, y)| json!([x.round(), y.round()]))
                .collect();
            out.insert("pts".into(), json!(pts));
        }
    }
    let shape = match verb {
        "highlight" => "box",
        "pen" => "stroke",
        "circle" if out.contains_key("w") => "ellipse",
        v => v,
    };
    out.insert("shape".into(), json!(shape));
    for k in ["label", "text", "color", "width", "n"] {
        if let Some(v) = c.args.get(k).filter(|v| !v.is_null()) {
            out.insert(k.into(), v.clone());
        }
    }
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use freefall_client_core::protocol::AxElement;
    use freefall_lines::commands::{Parsed, parse_line};

    use super::*;
    use crate::prompt::tests::look;

    fn draw(line: &str) -> Value {
        // A 1000x500 picture of a 2000x1000 screen.
        let l = look(vec![AxElement { role: "button".into(), x: 400, y: 200, w: 100, h: 20, ..Default::default() }]);
        let t = l.controls.as_ref().unwrap().table();
        match parse_line(line, Some(1000), Some(500), 0, Some(&t), true) {
            Some(Parsed::Command(c)) => shape(&c, &l).unwrap(),
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn shapes_land_in_desktop_pixels() {
        assert_eq!(draw("box 10 20 30 40 \"Here\" color=red"), json!({"shape": "box", "x": 20.0, "y": 40.0, "w": 60.0, "h": 80.0, "label": "Here", "color": "red"}));
        assert_eq!(draw("circle 100 100 25")["r"], 50.0);
        assert_eq!(draw("stroke 1 1 2 2 3 5")["pts"], json!([[2.0, 2.0], [4.0, 4.0], [6.0, 10.0]]));
        assert_eq!(draw("pen 10 10 5 5 -5 5")["pts"], json!([[20.0, 20.0], [30.0, 30.0], [20.0, 40.0]]));
        assert_eq!(draw("point 500 250 \"Click\"")["shape"], "point");
    }

    #[test]
    fn shapes_on_a_control_surround_it() {
        let b = draw("box #1 \"Save\"");
        assert_eq!((b["x"].as_f64(), b["w"].as_f64()), (Some(795.0), Some(210.0)));
        assert_eq!(draw("circle #1")["shape"], "ellipse");
        assert_eq!(draw("point #1")["x"], 900.0);
        assert_eq!(draw("step 2 #1 \"Then\"")["n"], 2);
        assert_eq!(draw("arrow #1")["x2"], 796.0);
    }
}
