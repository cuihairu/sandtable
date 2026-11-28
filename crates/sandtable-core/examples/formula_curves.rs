//! Curve library generator (doc ch. 25 data source).
//!
//! Samples representative expressions with the real formula evaluator
//! (`formula::compile` + `Formula::eval`) and writes SVG into
//! `docs/assets/formulas/` (inside the VitePress srcRoot, resolved as assets
//! at build time; absolute paths under public/ are not picked up by
//! rollup). The docs never hand-draw charts: this example is the source of
//! truth between curves and code — a failed expression compile panics, so
//! the syntax shown in the docs and the evaluator's capabilities never
//! drift apart.
//!
//! Run (repo root): `cargo run -p sandtable-core --example formula_curves`
//! Output is deterministic and diffable. The library itself does zero file
//! I/O (doc ch. 04 platform boundary unchanged): writing to disk happens
//! only in this example binary, never in the lib / wasm builds.

use std::fs;
use std::path::PathBuf;

use sandtable_core::formula;

/// One curve: expression source (shown verbatim in the docs) + line color +
/// dashed-or-not (a reference line).
struct Series {
    expr: &'static str,
    color: &'static str,
    dashed: bool,
}

const BLUE: &str = "#4c78a8";
const ORANGE: &str = "#f58518";
const GREEN: &str = "#54a24b";
const PURPLE: &str = "#b279a2";

/// One chart: file name, title (English — chart text never depends on CJK
/// glyphs), domain, y cap, and the curve group.
struct Figure {
    file: &'static str,
    title: &'static str,
    x_max: f64,
    y_max: f64,
    series: &'static [Series],
}

const FIGURES: &[Figure] = &[
    // Four-line growth-shape comparison: linear / quadratic / exponential
    // (constant-base power approximation).
    // The exponential crosses x^2 near x≈58 and dominates everything after —
    // the runaway point of long-horizon operation.
    Figure {
        file: "growth.svg",
        title: "Growth shapes: linear / power / exponential",
        x_max: 50.0,
        y_max: 2500.0,
        series: &[
            Series {
                expr: "x",
                color: BLUE,
                dashed: false,
            },
            Series {
                expr: "x^1.5",
                color: ORANGE,
                dashed: false,
            },
            Series {
                expr: "x^2",
                color: GREEN,
                dashed: false,
            },
            Series {
                expr: "1.15^x",
                color: PURPLE,
                dashed: false,
            },
        ],
    },
    // Three diminishing-returns shapes: square root (unbounded deceleration) /
    // rational (asymptotic saturation) / geometric (half-life saturation).
    Figure {
        file: "diminishing.svg",
        title: "Diminishing returns: sqrt / rational / geometric",
        x_max: 100.0,
        y_max: 100.0,
        series: &[
            Series {
                expr: "10 * x^0.5",
                color: BLUE,
                dashed: false,
            },
            Series {
                expr: "100 * x / (x + 25)",
                color: ORANGE,
                dashed: false,
            },
            Series {
                expr: "100 * (1 - 0.5^x)",
                color: GREEN,
                dashed: false,
            },
        ],
    },
    // Two cap shapes: clamp hard cap (everything above the line evaporates) vs
    // piecewise-reduction soft cap (the excess counts at half rate).
    // The dashed line is the uncapped reference.
    Figure {
        file: "softcap.svg",
        title: "Hard cap (clamp) vs soft cap (piecewise knee)",
        x_max: 100.0,
        y_max: 110.0,
        series: &[
            Series {
                expr: "clamp(x, 0, 100)",
                color: BLUE,
                dashed: false,
            },
            Series {
                expr: "x < 50 ? x : 50 + (x - 50) * 0.5",
                color: ORANGE,
                dashed: false,
            },
            Series {
                expr: "x",
                color: PURPLE,
                dashed: true,
            },
        ],
    },
    // Step quantization: one tier per 10 levels; the dashed line is the
    // linear reference.
    Figure {
        file: "ladder.svg",
        title: "Tier ladder: floor(x / 10) * 10 vs linear",
        x_max: 100.0,
        y_max: 100.0,
        series: &[
            Series {
                expr: "floor(x / 10) * 10",
                color: BLUE,
                dashed: false,
            },
            Series {
                expr: "x",
                color: PURPLE,
                dashed: true,
            },
        ],
    },
    // Piecewise threshold: zero yield below 30, linear from 30-60, capped at
    // 120 past 60; the dashed line is the linear reference.
    Figure {
        file: "bracket.svg",
        title: "Threshold bracket via nested ternary",
        x_max: 100.0,
        y_max: 130.0,
        series: &[
            Series {
                expr: "x < 30 ? 0 : (x < 60 ? (x - 30) * 2 : 120)",
                color: BLUE,
                dashed: false,
            },
            Series {
                expr: "x",
                color: PURPLE,
                dashed: true,
            },
        ],
    },
];

// Canvas and margins (px).
const W: f64 = 640.0;
const H: f64 = 360.0;
const MARGIN_L: f64 = 46.0;
const MARGIN_R: f64 = 14.0;
const MARGIN_T: f64 = 34.0;
const MARGIN_B: f64 = 34.0;
/// Sample points per curve (number of intervals).
const SAMPLES: usize = 200;

fn sx(x: f64, x_max: f64) -> f64 {
    MARGIN_L + (W - MARGIN_L - MARGIN_R) * x / x_max
}

fn sy(y: f64, y_max: f64) -> f64 {
    H - MARGIN_B - (H - MARGIN_T - MARGIN_B) * y / y_max
}

/// SVG text-node escaping (required when expressions contain < > &).
fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn fmt_tick(v: f64) -> String {
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.1}")
    }
}

fn render(fig: &Figure) -> String {
    let mut s = String::new();
    s.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{W}\" height=\"{H}\" \
         viewBox=\"0 0 {W} {H}\" font-family=\"sans-serif\">\n"
    ));
    s.push_str(&format!(
        "<rect width=\"{W}\" height=\"{H}\" fill=\"#ffffff\"/>\n"
    ));

    // Grid and ticks: 5 cells per axis.
    for i in 0..=5 {
        let gx = fig.x_max * i as f64 / 5.0;
        let px = sx(gx, fig.x_max);
        s.push_str(&format!(
            "<line x1=\"{px:.1}\" y1=\"{MARGIN_T}\" x2=\"{px:.1}\" y2=\"{H_MINUS_B}\" stroke=\"#e6e6e6\"/>\n",
            H_MINUS_B = H - MARGIN_B
        ));
        s.push_str(&format!(
            "<text x=\"{px:.1}\" y=\"{}\" font-size=\"10\" fill=\"#666\" text-anchor=\"middle\">{}</text>\n",
            H - MARGIN_B + 14.0,
            fmt_tick(gx)
        ));
        let gy = fig.y_max * i as f64 / 5.0;
        let py = sy(gy, fig.y_max);
        s.push_str(&format!(
            "<line x1=\"{MARGIN_L}\" y1=\"{py:.1}\" x2=\"{}\" y2=\"{py:.1}\" stroke=\"#e6e6e6\"/>\n",
            W - MARGIN_R
        ));
        s.push_str(&format!(
            "<text x=\"{}\" y=\"{py:.1}\" font-size=\"10\" fill=\"#666\" text-anchor=\"end\" \
             dominant-baseline=\"middle\">{}</text>\n",
            MARGIN_L - 6.0,
            fmt_tick(gy)
        ));
    }

    // Axis lines.
    s.push_str(&format!(
        "<line x1=\"{MARGIN_L}\" y1=\"{MARGIN_T}\" x2=\"{MARGIN_L}\" y2=\"{}\" stroke=\"#999\"/>\n",
        H - MARGIN_B
    ));
    s.push_str(&format!(
        "<line x1=\"{MARGIN_L}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"#999\"/>\n",
        H - MARGIN_B,
        W - MARGIN_R,
        H - MARGIN_B
    ));

    // Title.
    s.push_str(&format!(
        "<text x=\"{MARGIN_L}\" y=\"20\" font-size=\"13\" fill=\"#333\">{}</text>\n",
        esc(fig.title)
    ));

    // Curves: every point goes through the real evaluator; values beyond the
    // canvas are handled by clip, never silently rewritten.
    s.push_str(&format!(
        "<clipPath id=\"plot\"><rect x=\"{MARGIN_L}\" y=\"{MARGIN_T}\" width=\"{}\" height=\"{}\"/></clipPath>\n",
        W - MARGIN_L - MARGIN_R,
        H - MARGIN_T - MARGIN_B
    ));
    s.push_str("<g clip-path=\"url(#plot)\">\n");
    for ser in fig.series {
        let f = formula::compile(ser.expr, &["x"])
            .unwrap_or_else(|e| panic!("documented expression `{}` failed: {e}", ser.expr));
        let mut pts = String::new();
        for i in 0..=SAMPLES {
            let x = fig.x_max * i as f64 / SAMPLES as f64;
            let y = f.eval(&[x]);
            if i > 0 {
                pts.push(' ');
            }
            pts.push_str(&format!("{:.1},{:.1}", sx(x, fig.x_max), sy(y, fig.y_max)));
        }
        let dash = if ser.dashed {
            " stroke-dasharray=\"5 4\""
        } else {
            ""
        };
        s.push_str(&format!(
            "<polyline points=\"{pts}\" fill=\"none\" stroke=\"{}\" stroke-width=\"2\" \
             stroke-linejoin=\"round\"{dash}/>\n",
            ser.color
        ));
    }
    s.push_str("</g>\n");

    // Legend: top right, line swatch + verbatim expression (monospace).
    for (row, ser) in fig.series.iter().enumerate() {
        let y = MARGIN_T + 14.0 + 16.0 * row as f64;
        s.push_str(&format!(
            "<line x1=\"{}\" y1=\"{y}\" x2=\"{}\" y2=\"{y}\" stroke=\"{}\" stroke-width=\"2\"{}/>\n",
            W - MARGIN_R - 158.0,
            W - MARGIN_R - 138.0,
            ser.color,
            if ser.dashed { " stroke-dasharray=\"5 4\"" } else { "" }
        ));
        s.push_str(&format!(
            "<text x=\"{}\" y=\"{y}\" font-size=\"11\" font-family=\"monospace\" fill=\"#333\" \
             text-anchor=\"end\" dominant-baseline=\"middle\">{}</text>\n",
            W - MARGIN_R - 144.0,
            esc(ser.expr)
        ));
    }

    s.push_str("</svg>\n");
    s
}

fn main() {
    let out_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/assets/formulas");
    fs::create_dir_all(&out_dir).expect("create docs/assets/formulas");
    for fig in FIGURES {
        let path = out_dir.join(fig.file);
        fs::write(&path, render(fig)).expect("write svg");
        println!("written {}", path.display());
    }
}
