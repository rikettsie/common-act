//! Tantièmes: each lot's share of the common areas, which weights votes.

/// The tantièmes of one lot, or one household's voting weight
/// (`integer` columns). Always strictly positive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, sqlx::Type)]
#[sqlx(transparent)]
pub struct Tantiemes(i32);

/// A sum of tantièmes, such as a poll's yes weight (`bigint` columns).
/// Never negative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, sqlx::Type)]
#[sqlx(transparent)]
pub struct TantiemesTotal(i64);

/// Invalid tantièmes, or a sum too large to represent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TantiemesError {
    /// Tantièmes must be strictly positive.
    #[error("tantièmes must be strictly positive")]
    NotPositive,
    /// A total cannot be negative.
    #[error("a total of tantièmes cannot be negative")]
    Negative,
    /// The sum does not fit in a total.
    #[error("the sum of tantièmes is too large")]
    Overflow,
}

impl Tantiemes {
    /// Validates an amount of tantièmes.
    ///
    /// # Errors
    ///
    /// Returns [`TantiemesError::NotPositive`] for zero or a negative amount.
    pub fn new(amount: i32) -> Result<Self, TantiemesError> {
        if amount > 0 {
            Ok(Self(amount))
        } else {
            Err(TantiemesError::NotPositive)
        }
    }

    /// The amount.
    pub fn get(self) -> i32 {
        self.0
    }
}

impl TantiemesTotal {
    /// A total of zero.
    pub const ZERO: Self = Self(0);

    /// Validates a total, for example one read back from the database.
    ///
    /// # Errors
    ///
    /// Returns [`TantiemesError::Negative`] for a negative total.
    pub fn new(total: i64) -> Result<Self, TantiemesError> {
        if total >= 0 {
            Ok(Self(total))
        } else {
            Err(TantiemesError::Negative)
        }
    }

    /// The total.
    pub fn get(self) -> i64 {
        self.0
    }

    /// Adds tantièmes to the total.
    ///
    /// # Errors
    ///
    /// Returns [`TantiemesError::Overflow`] if the result does not fit.
    pub fn checked_add(self, tantiemes: Tantiemes) -> Result<Self, TantiemesError> {
        self.0
            .checked_add(i64::from(tantiemes.0))
            .map(Self)
            .ok_or(TantiemesError::Overflow)
    }

    /// Adds two totals.
    ///
    /// # Errors
    ///
    /// Returns [`TantiemesError::Overflow`] if the result does not fit.
    pub fn checked_add_total(self, other: Self) -> Result<Self, TantiemesError> {
        self.0
            .checked_add(other.0)
            .map(Self)
            .ok_or(TantiemesError::Overflow)
    }

    /// Sums the given tantièmes.
    ///
    /// # Errors
    ///
    /// Returns [`TantiemesError::Overflow`] if the sum does not fit.
    pub fn sum(tantiemes: impl IntoIterator<Item = Tantiemes>) -> Result<Self, TantiemesError> {
        tantiemes
            .into_iter()
            .try_fold(Self::ZERO, Self::checked_add)
    }
}

impl From<Tantiemes> for TantiemesTotal {
    fn from(tantiemes: Tantiemes) -> Self {
        Self(i64::from(tantiemes.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_or_negative_tantiemes_are_rejected() {
        assert_eq!(Tantiemes::new(0), Err(TantiemesError::NotPositive));
        assert_eq!(Tantiemes::new(-5), Err(TantiemesError::NotPositive));
    }

    #[test]
    fn negative_total_is_rejected() {
        assert_eq!(TantiemesTotal::new(-1), Err(TantiemesError::Negative));
    }

    #[test]
    fn sum_adds_every_lot() {
        let lots = [42, 58, 100].map(|amount| Tantiemes::new(amount).unwrap());
        assert_eq!(TantiemesTotal::sum(lots).unwrap().get(), 200);
    }

    #[test]
    fn sum_of_nothing_is_zero() {
        assert_eq!(TantiemesTotal::sum([]).unwrap(), TantiemesTotal::ZERO);
    }

    #[test]
    fn totals_add_up() {
        let yes = TantiemesTotal::new(600).unwrap();
        let no = TantiemesTotal::new(400).unwrap();
        assert_eq!(yes.checked_add_total(no).unwrap().get(), 1000);
    }

    #[test]
    fn adding_totals_detects_overflow() {
        let near_max = TantiemesTotal::new(i64::MAX).unwrap();
        let one = TantiemesTotal::new(1).unwrap();
        assert_eq!(
            near_max.checked_add_total(one),
            Err(TantiemesError::Overflow)
        );
    }

    #[test]
    fn household_weight_converts_to_a_total() {
        let weight = Tantiemes::new(57).unwrap();
        assert_eq!(TantiemesTotal::from(weight).get(), i64::from(weight.get()));
    }

    #[test]
    fn overflowing_sum_is_an_error_not_a_wrap() {
        let near_max = TantiemesTotal::new(i64::MAX - 1).unwrap();
        let result = near_max.checked_add(Tantiemes::new(2).unwrap());
        assert_eq!(result, Err(TantiemesError::Overflow));
    }
}
