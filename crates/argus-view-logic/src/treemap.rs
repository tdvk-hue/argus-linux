/// Squarified treemap layout for Argus's "Distribution" process view.

#[derive(Clone, Debug)]
pub struct TreemapInput {
    pub id: String,
    pub label: String,
    pub sublabel: String,
    pub value: f64,
    pub color_index: usize,
    pub pid: Option<i32>,
}

#[derive(Clone, Debug)]
pub struct TreemapRect {
    pub id: String,
    pub label: String,
    pub sublabel: String,
    pub value: f64,
    pub color_index: usize,
    pub pid: Option<i32>,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub fn layout_treemap(
    mut items: Vec<TreemapInput>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Vec<TreemapRect> {
    items.retain(|it| it.value > 0.0 && it.value.is_finite());
    if items.is_empty() || w <= 2.0 || h <= 2.0 {
        return Vec::new();
    }
    items.sort_by(|a, b| {
        b.value
            .partial_cmp(&a.value)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let total: f64 = items.iter().map(|i| i.value).sum();
    if total <= 0.0 {
        return Vec::new();
    }
    let area = w * h;
    let areas: Vec<f64> = items.iter().map(|i| i.value / total * area).collect();

    let mut out = Vec::with_capacity(items.len());
    squarify(&items, &areas, 0, x, y, w, h, &mut out);
    out
}

#[allow(clippy::too_many_arguments)]
fn squarify(
    items: &[TreemapInput],
    areas: &[f64],
    start: usize,
    mut x: f64,
    mut y: f64,
    mut w: f64,
    mut h: f64,
    out: &mut Vec<TreemapRect>,
) {
    let mut i = start;
    while i < items.len() && w > 1.0 && h > 1.0 {
        let short_side = w.min(h);
        let mut row_end = i + 1;
        let mut row_sum = areas[i];
        let mut best_worst = worst_aspect(row_sum, areas[i], areas[i], short_side);

        while row_end < items.len() {
            let next_sum = row_sum + areas[row_end];
            let next_worst = worst_aspect(next_sum, areas[i], areas[row_end], short_side);
            if next_worst <= best_worst {
                row_sum = next_sum;
                best_worst = next_worst;
                row_end += 1;
            } else {
                break;
            }
        }

        if w >= h {
            let strip_w = (row_sum / h).min(w);
            let mut cy = y;
            for k in i..row_end {
                let rh = if strip_w > 0.0 { areas[k] / strip_w } else { 0.0 };
                out.push(TreemapRect {
                    id: items[k].id.clone(),
                    label: items[k].label.clone(),
                    sublabel: items[k].sublabel.clone(),
                    value: items[k].value,
                    color_index: items[k].color_index,
                    pid: items[k].pid,
                    x,
                    y: cy,
                    w: strip_w,
                    h: rh,
                });
                cy += rh;
            }
            x += strip_w;
            w = (w - strip_w).max(0.0);
        } else {
            let strip_h = (row_sum / w).min(h);
            let mut cx = x;
            for k in i..row_end {
                let rw = if strip_h > 0.0 { areas[k] / strip_h } else { 0.0 };
                out.push(TreemapRect {
                    id: items[k].id.clone(),
                    label: items[k].label.clone(),
                    sublabel: items[k].sublabel.clone(),
                    value: items[k].value,
                    color_index: items[k].color_index,
                    pid: items[k].pid,
                    x: cx,
                    y,
                    w: rw,
                    h: strip_h,
                });
                cx += rw;
            }
            y += strip_h;
            h = (h - strip_h).max(0.0);
        }

        i = row_end;
    }
}

fn worst_aspect(sum: f64, max_a: f64, min_a: f64, side: f64) -> f64 {
    if sum <= 0.0 || min_a <= 0.0 || side <= 0.0 {
        return f64::INFINITY;
    }
    let s2 = side * side;
    let sum2 = sum * sum;
    (s2 * max_a / sum2).max(sum2 / (s2 * min_a))
}
