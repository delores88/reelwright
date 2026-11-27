use crate::features::DIM;

fn dist(a: &[f32; DIM], b: &[f32; DIM]) -> f32 {
    (a.iter().zip(b).map(|(x, y)| (x - y) * (x - y)).sum::<f32>() / DIM as f32).sqrt()
}

/// Dynamic time warping with the three standard steps. The score is the cost of the best path
/// divided by its number of steps, so long and short clips are comparable. Lower is closer;
/// identical clips score 0.
pub fn normalized_cost(a: &[[f32; DIM]], b: &[[f32; DIM]]) -> f32 {
    if a.is_empty() || b.is_empty() {
        return f32::INFINITY;
    }
    let (n, m) = (a.len(), b.len());
    let inf = f32::INFINITY;
    // (cost, steps) of the best path into each cell, row by row.
    let mut prev: Vec<(f32, u32)> = vec![(inf, 0); m];
    let mut cur: Vec<(f32, u32)> = vec![(inf, 0); m];
    for i in 0..n {
        for j in 0..m {
            let d = dist(&a[i], &b[j]);
            let best = if i == 0 && j == 0 {
                (0.0, 0)
            } else {
                let mut cand = [(inf, 0u32); 3];
                if i > 0 {
                    cand[0] = prev[j];
                }
                if j > 0 {
                    cand[1] = cur[j - 1];
                }
                if i > 0 && j > 0 {
                    cand[2] = prev[j - 1];
                }
                *cand.iter().min_by(|x, y| x.0.total_cmp(&y.0)).unwrap()
            };
            cur[j] = (best.0 + d, best.1 + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    let (c, l) = prev[m - 1];
    c / l as f32
}

/// Align the whole `template` to a prefix of `long` (both start together; `long` may run on).
/// Returns the frame of `long` where the template ends, by the lowest cost per step.
pub fn open_end(template: &[[f32; DIM]], long: &[[f32; DIM]]) -> Option<usize> {
    if template.is_empty() || long.is_empty() {
        return None;
    }
    let (n, m) = (template.len(), long.len());
    let inf = f32::INFINITY;
    let mut prev: Vec<(f32, u32)> = vec![(inf, 0); m];
    let mut cur: Vec<(f32, u32)> = vec![(inf, 0); m];
    for i in 0..n {
        for j in 0..m {
            let d = dist(&template[i], &long[j]);
            let best = if i == 0 && j == 0 {
                (0.0, 0)
            } else {
                let mut cand = [(inf, 0u32); 3];
                if i > 0 {
                    cand[0] = prev[j];
                }
                if j > 0 {
                    cand[1] = cur[j - 1];
                }
                if i > 0 && j > 0 {
                    cand[2] = prev[j - 1];
                }
                *cand.iter().min_by(|x, y| x.0.total_cmp(&y.0)).unwrap()
            };
            cur[j] = (best.0 + d, best.1 + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    (0..m).filter(|&j| prev[j].0.is_finite()).min_by(|&a, &b| (prev[a].0 / prev[a].1 as f32).total_cmp(&(prev[b].0 / prev[b].1 as f32)))
}
