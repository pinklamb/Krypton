//! Python's `sum()` of floats, exactly. Since Python 3.12 it adds with a running compensation (Kahan-Neumaier), so the last bits of a mean differ
//! from a plain left-to-right sum; the parity script compares those bits.

/// `sum(values)` as `CPython` 3.12 and later compute it for floats.
#[must_use]
pub fn python_sum(values: &[f64]) -> f64 {
    let (mut total, mut compensation) = (0.0_f64, 0.0_f64);
    for &value in values {
        let next = total + value;
        compensation += if total.abs() >= value.abs() { (total - next) + value } else { (value - next) + total };
        total = next;
    }
    if compensation.is_normal() || compensation.is_subnormal() {
        total += compensation;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::python_sum;

    // A compensated sum keeps what a plain sum loses.
    #[test]
    fn test_compensated_sum() {
        // Python 3.13: sum([0.1] * 10) == 1.0, while a plain loop gives 0.9999999999999999
        assert!((python_sum(&[0.1; 10]) - 1.0).abs() < f64::EPSILON * 0.5);
    }
}
