//! Exact fixed-point amounts.

use std::fmt;

/// Largest supported number of decimal places.
pub const MAX_SCALE: u32 = 38;

/// An unsigned amount equal to `atoms / 10^scale`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amount {
    atoms: u128,
    scale: u32,
}

impl Amount {
    /// Returns `None` when the scale is larger than [`MAX_SCALE`].
    pub const fn new(atoms: u128, scale: u32) -> Option<Self> {
        if scale > MAX_SCALE {
            return None;
        }
        Some(Self { atoms, scale })
    }

    pub const fn atoms(self) -> u128 {
        self.atoms
    }

    pub const fn scale(self) -> u32 {
        self.scale
    }

    pub const fn is_zero(self) -> bool {
        self.atoms == 0
    }

    /// Exact decimal text with at least `min_decimals` places.
    ///
    /// Only trailing zeros are dropped or added, so the text always equals
    /// the stored value. Nothing is rounded.
    pub fn to_decimal(self, min_decimals: u32) -> String {
        let digits = self.atoms.to_string();
        let scale = self.scale as usize;
        let min = min_decimals.min(MAX_SCALE) as usize;

        let (whole, mut fraction) = if digits.len() > scale {
            let split = digits.len() - scale;
            (digits[..split].to_owned(), digits[split..].to_owned())
        } else {
            ("0".to_owned(), format!("{digits:0>scale$}"))
        };

        while fraction.len() > min && fraction.ends_with('0') {
            fraction.pop();
        }
        while fraction.len() < min {
            fraction.push('0');
        }

        if fraction.is_empty() {
            whole
        } else {
            format!("{whole}.{fraction}")
        }
    }
}

/// Every stored decimal place, with no trimming.
impl fmt::Display for Amount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_decimal(self.scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(atoms: u128, scale: u32) -> Amount {
        Amount::new(atoms, scale).expect("supported scale")
    }

    #[test]
    fn usd_atoms_at_scale_18_print_exactly() {
        let cash = amount(6_400_000_000_000_000_000, 18);
        assert_eq!(cash.to_decimal(2), "6.40");
        assert_eq!(cash.to_decimal(0), "6.4");
        assert_eq!(cash.to_string(), "6.400000000000000000");
    }

    #[test]
    fn small_and_zero_values_keep_their_leading_zeros() {
        assert_eq!(amount(4_000, 8).to_string(), "0.00004000");
        assert_eq!(amount(4_000, 8).to_decimal(0), "0.00004");
        assert_eq!(amount(0, 8).to_decimal(2), "0.00");
        assert_eq!(amount(0, 0).to_decimal(0), "0");
        assert_eq!(amount(7, 0).to_decimal(2), "7.00");
    }

    #[test]
    fn nonzero_digits_are_never_dropped() {
        let one_atom = amount(1, 18);
        assert_eq!(one_atom.to_decimal(2), "0.000000000000000001");
        let fee = amount(200_000_000_000_000_001, 18);
        assert_eq!(fee.to_decimal(2), "0.200000000000000001");
    }

    #[test]
    fn largest_value_does_not_overflow() {
        assert_eq!(
            amount(u128::MAX, 18).to_decimal(2),
            "340282366920938463463.374607431768211455"
        );
        assert_eq!(amount(u128::MAX, MAX_SCALE).to_string().len(), 40);
    }

    #[test]
    fn unsupported_scale_is_rejected() {
        assert!(Amount::new(1, MAX_SCALE).is_some());
        assert!(Amount::new(1, MAX_SCALE + 1).is_none());
    }
}
