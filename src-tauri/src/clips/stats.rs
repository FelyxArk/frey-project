//! As poucas contas de estatistica que os clipes usam, com as mesmas regras do numpy.

/// Limita sem entrar em panico quando o arredondamento deixa o minimo acima do maximo.
pub fn clip(v: f64, low: f64, high: f64) -> f64 {
    v.max(low).min(high)
}

/// Arredonda o meio para o par, como o Python.
pub fn py_round(v: f64) -> f64 {
    v.round_ties_even()
}

/// Percentil com interpolacao linear. Vazio devolve 0.
pub fn percentile(values: &[f64], percent: f64) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut v = values.to_vec();
    let at = percent / 100.0 * (v.len() - 1) as f64;
    let (low, part) = (at.floor() as usize, at.fract());
    let (_, a, above) = v.select_nth_unstable_by(low, f64::total_cmp);
    let a = *a;
    let b = above.iter().copied().fold(f64::INFINITY, f64::min);
    if part == 0.0 || above.is_empty() { a } else { a + (b - a) * part }
}

pub fn median(values: &[f64]) -> f64 {
    percentile(values, 50.0)
}

/// Interpolacao linear; fora do intervalo vale a ponta. `xs` nao diminui.
pub fn interp(x: f64, xs: &[f64], ys: &[f64]) -> f64 {
    let after = xs.partition_point(|v| *v <= x);
    if after == 0 {
        return ys[0];
    }
    if after == xs.len() {
        return ys[after - 1];
    }
    let (x0, x1, y0, y1) = (xs[after - 1], xs[after], ys[after - 1], ys[after]);
    y0 + (y1 - y0) * (x - x0) / (x1 - x0)
}

/// Media movel centrada de `width` pontos (impar), contando zero fora das pontas.
pub fn smooth(values: &[f64], width: usize) -> Vec<f64> {
    let half = width / 2;
    let mut sum = vec![0.0; values.len() + 1];
    for (i, v) in values.iter().enumerate() {
        sum[i + 1] = sum[i] + v;
    }
    (0..values.len()).map(|i| (sum[(i + half + 1).min(values.len())] - sum[i.saturating_sub(half)]) / width as f64).collect()
}

/// Mediana movel, calculada a cada `step` pontos e interpolada entre eles.
pub fn moving_median(values: &[f64], width: usize, step: usize) -> Vec<f64> {
    let at: Vec<usize> = (0..values.len()).step_by(step).collect();
    let xs: Vec<f64> = at.iter().map(|i| *i as f64).collect();
    let ys: Vec<f64> = at.iter().map(|&i| median(&values[i.saturating_sub(width / 2)..(i + width / 2 + 1).min(values.len())])).collect();
    (0..values.len()).map(|i| interp(i as f64, &xs, &ys)).collect()
}

/// Posicao do primeiro maior valor.
pub fn first_max(values: &[f64]) -> usize {
    let mut best = 0;
    for (i, v) in values.iter().enumerate() {
        if *v > values[best] {
            best = i;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contas_iguais_as_do_numpy() {
        assert_eq!(percentile(&[4.0, 1.0, 3.0, 2.0], 50.0), 2.5);
        assert_eq!(percentile(&[1.0, 2.0, 3.0, 4.0, 5.0], 90.0), 4.6);
        assert_eq!(median(&[5.0]), 5.0);
        assert_eq!(interp(1.5, &[0.0, 1.0, 1.0, 2.0], &[0.0, 1.0, 5.0, 7.0]), 6.0);
        assert_eq!(interp(-3.0, &[0.0, 1.0], &[2.0, 9.0]), 2.0);
        assert_eq!(smooth(&[3.0, 0.0, 0.0, 6.0], 3), vec![1.0, 1.0, 2.0, 2.0]);
        assert_eq!(first_max(&[1.0, 7.0, 7.0]), 1);
        assert_eq!((py_round(2.5), py_round(3.5)), (2.0, 4.0));
        // O minimo pode passar do maximo por erro de arredondamento: nao pode derrubar o app.
        assert_eq!(clip(5.0, 540.0000000000001, 540.0), 540.0);
    }
}
